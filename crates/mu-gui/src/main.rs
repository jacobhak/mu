//! mu's desktop app: one window, and the tiles in it (docs/design/gui.md). The views draw mu-front's state; the
//! session tile (`session.rs`) is the one the first window opens, attached to an agent the app starts.

// Views the scenes draw (`--features shots`) before the app wires them are the one kind of dead code left: the
// shots build has no dead code, the app build allows what only scenes reach. Phases 6 and 7 of
// docs/design/gui-remediation-plan.md wire them, and Phase 8 deletes this line.
#![cfg_attr(not(feature = "shots"), allow(dead_code))]

mod app;
mod assets;
mod bridge;
mod child;
mod cursor;
#[cfg(test)]
mod e2e;
mod guard;
mod history;
mod hosts;
mod io;
mod keys;
mod launch;
mod layouts;
mod menus;
mod notify;
mod palette;
mod quit;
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
mod views;
mod watch;
mod workspace;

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
    // `--profile <name>` / `--profile=<name>`: start under that profile.
    if let Some(name) = parse_profile_arg(std::env::args().skip(1)) {
        match name {
            Ok(p) => mu_common::paths::set_profile(Some(p)),
            Err(why) => {
                eprintln!("mu-gui: {why}");
                std::process::exit(2);
            }
        }
    }
    // What the app reads from disk is read here, before the window exists: the UI thread reads nothing after.
    let pre = app::Preload::read();
    gpui_platform::application().with_assets(assets::Assets).run(|cx: &mut App| {
        gpui_component::init(cx);
        theme::resolve_mono(&cx.text_system().all_font_names());
        app::start(cx, pre);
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
