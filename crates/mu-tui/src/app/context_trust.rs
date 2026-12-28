//! `/context`: per-session context limits and host-managed `@`-import trust.

use super::*;
use crate::host::context::{self as hctx, RefusedImport, Trusted, dirs_of};
use crate::widgets::overlay::Overlay;
use crate::widgets::select::{Item, Select};
use mu_front::context_cmd::{self, ContextCmd};

impl App {
    pub(super) fn context_cmd(&mut self, arg: &str) {
        match context_cmd::parse(arg) {
            Err(e) => self.error(&e),
            Ok(ContextCmd::Help) => self.notice(context_cmd::USAGE),
            Ok(ContextCmd::List) => self.context_list(),
            Ok(ContextCmd::Limit(_)) if self.cold.is_some() => self.notice(super::cold::NEEDS_OPEN),
            Ok(ContextCmd::Limit(max)) => self.send(Command::SetContextLimit(max)),
            Ok(ContextCmd::Trust(dir)) => {
                let dirs = dir.map(|d| {
                    vec![mu_common::paths::expand_tilde(&d, &paths::home()).unwrap_or_else(|| self.cwd.join(d))]
                });
                self.trust_context_dirs(dirs);
            }
            Ok(ContextCmd::Untrust(dir)) => self.untrust_context_dir(&dir),
        }
    }

    fn context_list(&mut self) {
        self.host_call(hctx::CONTEXT_LIST, &(), |app, r: Result<Vec<PathBuf>, String>| {
            let Ok(dirs) = r.map_err(|e| app.error(&e)) else { return };
            app.notice(&if dirs.is_empty() {
                "no directories are trusted for @-imports; /context trust DIR adds one".to_string()
            } else {
                let rows: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
                format!("context files may @-import from:\n{}", rows.join("\n"))
            });
        });
    }

    /// The startup offer: each refused import with its file and the directory trusting would allow.
    pub(super) fn open_context_trust(&mut self, refused: &[RefusedImport]) {
        let mut context = String::new();
        for r in refused {
            context.push_str(&format!("{}\n  @{}\n", r.importer.display(), r.path.display()));
        }
        context.push_str(&format!(
            "\nTrusting a directory allows every file under it (symlinks resolved), for any context file.\n{}",
            dirs_of(refused).iter().map(|d| format!("  {}", d.display())).collect::<Vec<_>>().join("\n")
        ));
        let items = vec![
            Item {
                label: "Trust".into(),
                detail: "import from these directories; /context untrust removes one".into(),
            },
            Item {
                label: "Not now".into(),
                detail: "the imports stay skipped; /context trust allows them later".into(),
            },
        ];
        let sel =
            Select::new("Allow context files to import from outside the project?", items).context(context.trim_end());
        self.open_overlay(Overlay::ContextTrust { sel, dirs: dirs_of(refused) });
    }

    /// After a directory switch: the imports are refused again there, which is not worth a dialog mid-session.
    pub(super) fn notice_refused_imports(&mut self, refused: &[RefusedImport]) {
        let dirs: Vec<String> = dirs_of(refused).iter().map(|d| d.display().to_string()).collect();
        self.notice(&format!(
            "context files here import from outside the project and mu's directories, so those imports are skipped: {}\n/context trust allows them",
            dirs.join(", ")
        ));
    }

    /// Trusts `dirs`, or the directories of the imports refused now, then has the session read the files again.
    pub(super) fn trust_context_dirs(&mut self, dirs: Option<Vec<PathBuf>>) {
        self.host_call(hctx::CONTEXT_TRUST, &dirs, |app, r: Result<Trusted, String>| match r {
            Ok(t) => {
                let names: Vec<String> = t.dirs.iter().map(|d| d.display().to_string()).collect();
                app.notice(&format!("context files may @-import from {}", names.join(", ")));
                app.send(Command::ReloadContext);
                app.refresh_commands();
                if !t.refused.is_empty() {
                    app.notice_refused_imports(&t.refused);
                }
            }
            Err(e) => app.error(&e),
        });
    }

    fn untrust_context_dir(&mut self, dir: &str) {
        let path = mu_common::paths::expand_tilde(dir, &paths::home()).unwrap_or_else(|| self.cwd.join(dir));
        let shown = path.clone();
        self.host_call(hctx::CONTEXT_UNTRUST, &path, move |app, r: Result<bool, String>| match r {
            Ok(true) => {
                app.notice(&format!("no longer trusting {}", shown.display()));
                app.send(Command::ReloadContext);
                app.refresh_commands();
            }
            Ok(false) => app.error(&format!("{} is not a trusted directory; see /context list", shown.display())),
            Err(e) => app.error(&e),
        });
    }
}
