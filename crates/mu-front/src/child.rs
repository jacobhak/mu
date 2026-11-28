//! Programs the UI runs with its terminal handed over (`$EDITOR`, `mu take`, `mu --attach`, a gateway sign-in),
//! and what happens once each has exited. The front end runs a `RunChild`, then gives `child_done` the exit
//! and carries out the effects it returns; a host call it asks for comes back to `reply`.

use crate::host::gateway_login::{GATEWAY_LOGIN_DONE, LoginCommand};
use crate::host::models::REFRESH_SOURCE;
use crate::host::plans::WRITE_FILE;
use crate::host::sessions::AttachTarget;
use serde_json::Value;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

/// A program to run on the UI's terminal, and what to do when it exits.
pub struct RunChild {
    pub argv: Vec<OsString>,
    pub env: Vec<(String, String)>,
    pub cwd: Option<PathBuf>,
    pub then: ChildThen,
}

/// What to do when a child that owned the terminal exits.
pub enum ChildThen {
    /// The external editor was run on the composer text kept in this file.
    ComposerEdit(PathBuf),
    /// The editor was run on a private copy of the plan file shown in the review overlay.
    DocEdit(HostEdit),
    /// The editor was run on a private copy of a memory file from `/memory`.
    MemoryEdit(HostEdit),
    /// `mu take` ran on the terminal for a session picked in the jobs panel.
    Take,
    /// `mu --attach` ran on the terminal for a session another host listed.
    Attach,
    /// The editor was run on a copy of a host file made by `/open`, in this directory, which goes now.
    OpenCopy(PathBuf),
    /// The gateway plugin's sign-in program ran on the terminal, from `/login`.
    GatewayLogin,
}

/// A host file being edited on this machine: the copy the editor works on, and the text it had.
pub struct HostEdit {
    pub host: PathBuf,
    pub tmp: PathBuf,
    pub before: String,
}

impl ChildThen {
    /// Ctrl-C reaches the program, not the UI that is waiting for it.
    pub fn ctrl_c_to_child(&self) -> bool {
        matches!(self, ChildThen::Take | ChildThen::Attach | ChildThen::GatewayLogin)
    }

    /// Why an empty `argv` cannot run.
    pub fn no_program(&self) -> &'static str {
        match self {
            ChildThen::GatewayLogin => "the gateway plugin named no program",
            _ => "no program to run",
        }
    }
}

impl RunChild {
    /// `$VISUAL`/`$EDITOR` (the caller's pick) on `path`.
    pub fn editor(editor: &str, path: &Path, then: ChildThen) -> Self {
        let argv: Vec<OsString> =
            vec!["sh".into(), "-c".into(), format!("{editor} \"$1\"").into(), "sh".into(), path.into()];
        Self { argv, env: Vec::new(), cwd: None, then }
    }

    /// `mu take <session>`.
    pub fn take(exe: &Path, session: &Path) -> Self {
        Self {
            argv: vec![exe.into(), "take".into(), session.into()],
            env: Vec::new(),
            cwd: None,
            then: ChildThen::Take,
        }
    }

    /// `mu --attach COMMAND`; the target's helper becomes `MU_ATTACH_HELPER` and its state key `--state-key`.
    pub fn attach(exe: &Path, target: &AttachTarget, then: ChildThen) -> Self {
        let mut argv: Vec<OsString> = vec![exe.into(), "--attach".into(), (&target.command).into()];
        if let Some(key) = &target.state_key {
            argv.extend(["--state-key".into(), key.into()]);
        }
        let env = target.helper.iter().map(|h| ("MU_ATTACH_HELPER".to_string(), h.clone())).collect();
        Self { argv, env, cwd: None, then }
    }

    /// The gateway plugin's sign-in program.
    pub fn gateway_login(c: LoginCommand) -> Self {
        let argv = c.argv.into_iter().map(OsString::from).collect();
        Self { argv, env: c.env, cwd: None, then: ChildThen::GatewayLogin }
    }
}

/// What the UI does after a child exited, or after a host call it asked for was answered.
#[derive(Debug, PartialEq)]
pub enum Effect {
    Notice(String),
    Error(String),
    /// The composer's text becomes this.
    SetComposer(String),
    /// Open the Sessions tab.
    OpenSessions,
    /// The plan under review has this text now.
    SetReview(String),
    /// Call the host; its answer goes to `reply` with `next`.
    HostCall {
        name: &'static str,
        args: Value,
        next: Next,
    },
}

/// What a host call asked for here does with its answer.
#[derive(Debug, PartialEq)]
pub enum Next {
    /// The host was told the sign-in ended; `outcome` is how it went.
    LoginDone { outcome: Result<(), String> },
    /// The gateway's model list was read again.
    LoginRefreshed,
    /// The changed text of a host file was written.
    Written { what: &'static str, text: String, review: bool },
}

fn editor_status(status: Result<ExitStatus, String>) -> Result<bool, String> {
    status.map(|s| s.success()).map_err(|e| format!("editor failed: {e}"))
}

/// What to do now that the program `then` ran has exited with `status`.
pub fn child_done(then: ChildThen, status: Result<ExitStatus, String>) -> Vec<Effect> {
    match then {
        ChildThen::ComposerEdit(path) => {
            let mut fx = Vec::new();
            match editor_status(status) {
                Ok(true) => {
                    if let Ok(t) = std::fs::read_to_string(&path) {
                        fx.push(Effect::SetComposer(t.trim_end_matches('\n').to_string()));
                    }
                }
                Ok(false) => {}
                Err(e) => fx.push(Effect::Error(e)),
            }
            let _ = std::fs::remove_file(&path);
            fx
        }
        ChildThen::Take => returned(status, "mu take", "back from mu take"),
        ChildThen::Attach => returned(status, "mu --attach", "back from the attached session"),
        ChildThen::GatewayLogin => {
            let outcome = match status {
                Ok(s) if s.success() => Ok(()),
                Ok(s) => Err(format!("the sign-in exited with {s}")),
                Err(e) => Err(format!("cannot run the sign-in: {e}")),
            };
            vec![Effect::HostCall { name: GATEWAY_LOGIN_DONE, args: Value::Null, next: Next::LoginDone { outcome } }]
        }
        ChildThen::OpenCopy(dir) => {
            let fx = status.err().map(|e| Effect::Error(format!("editor failed: {e}"))).into_iter().collect();
            let _ = std::fs::remove_dir_all(dir);
            fx
        }
        ChildThen::MemoryEdit(edit) => host_edit_done(edit, status, "memory file", false),
        ChildThen::DocEdit(edit) => host_edit_done(edit, status, "plan", true),
    }
}

fn returned(status: Result<ExitStatus, String>, program: &str, back: &str) -> Vec<Effect> {
    let said = match status {
        Ok(s) if s.success() => Effect::Notice(back.into()),
        Ok(s) => Effect::Error(format!("{program} exited with {s}")),
        Err(e) => Effect::Error(format!("cannot run {program}: {e}")),
    };
    vec![said, Effect::OpenSessions]
}

/// The editor exited on a copy of a host file: a changed text is written back to the host.
fn host_edit_done(edit: HostEdit, status: Result<ExitStatus, String>, what: &'static str, review: bool) -> Vec<Effect> {
    let HostEdit { host, tmp, before } = edit;
    let text = std::fs::read_to_string(&tmp);
    let _ = std::fs::remove_file(&tmp);
    match editor_status(status) {
        Ok(true) => {}
        Ok(false) => return Vec::new(),
        Err(e) => return vec![Effect::Error(e)],
    }
    let text = match text {
        Ok(t) => t,
        Err(e) => return vec![Effect::Error(format!("cannot read {what}: {e}"))],
    };
    if text == before {
        return Vec::new();
    }
    let args = crate::host::encode(&crate::host::plans::WriteFile { path: host, text: text.clone() });
    vec![Effect::HostCall { name: WRITE_FILE, args, next: Next::Written { what, text, review } }]
}

/// The host's answer to a call `child_done` or an earlier `reply` asked for.
pub fn reply(next: Next, r: Result<Value, String>) -> Vec<Effect> {
    match next {
        Next::LoginDone { outcome } => {
            let mut fx = Vec::new();
            if let Err(e) = crate::host::decode::<()>(r) {
                fx.push(Effect::Error(format!("the gateway could not keep the sign-in: {e}")));
            }
            match outcome {
                Ok(()) => fx.push(Effect::HostCall {
                    name: REFRESH_SOURCE,
                    args: crate::host::encode(&"gateway".to_string()),
                    next: Next::LoginRefreshed,
                }),
                Err(e) => fx.push(Effect::Error(e)),
            }
            fx
        }
        Next::LoginRefreshed => {
            let said = match crate::host::decode::<Option<String>>(r)
                .unwrap_or_else(|e| Some(format!("gateway models unavailable: {e}")))
            {
                None => "signed in; /switch lists the gateway's models".to_string(),
                Some(why) => format!("signed in, but {why}"),
            };
            vec![Effect::Notice(said)]
        }
        Next::Written { what, text, review } => match crate::host::decode::<()>(r) {
            Ok(()) if review => vec![Effect::SetReview(text)],
            Ok(()) => Vec::new(),
            Err(e) => vec![Effect::Error(format!("cannot write {what}: {e}"))],
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    fn exit(code: i32) -> Result<ExitStatus, String> {
        Ok(ExitStatus::from_raw(code << 8))
    }

    fn scratch(name: &str, text: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("mu-front-child-{}-{name}", std::process::id()));
        std::fs::write(&p, text).unwrap();
        p
    }

    #[test]
    fn the_composer_edit_is_read_back_after_a_success_and_the_file_always_goes() {
        let p = scratch("composer-ok", "a\nb\n\n");
        assert_eq!(child_done(ChildThen::ComposerEdit(p.clone()), exit(0)), [Effect::SetComposer("a\nb".into())]);
        assert!(!p.exists());
        let p = scratch("composer-fail", "x");
        assert!(child_done(ChildThen::ComposerEdit(p.clone()), exit(1)).is_empty() && !p.exists());
        let p = scratch("composer-err", "x");
        assert_eq!(
            child_done(ChildThen::ComposerEdit(p.clone()), Err("gone".into())),
            [Effect::Error("editor failed: gone".into())]
        );
        assert!(!p.exists());
    }

    #[test]
    fn a_changed_host_file_is_written_back_and_its_review_text_set_after_the_write() {
        let tmp = scratch("host", "after");
        let edit = HostEdit { host: "/h/f.md".into(), tmp: tmp.clone(), before: "before".into() };
        let fx = child_done(ChildThen::DocEdit(edit), exit(0));
        assert!(!tmp.exists());
        let [Effect::HostCall { name, args, next }] = <[Effect; 1]>::try_from(fx).unwrap() else { panic!() };
        assert_eq!((name, args["text"].as_str()), (WRITE_FILE, Some("after")));
        assert_eq!(reply(next, Ok(Value::Null)), [Effect::SetReview("after".into())]);
        let next = Next::Written { what: "plan", text: "t".into(), review: true };
        assert_eq!(reply(next, Err("no".into())), [Effect::Error("cannot write plan: no".into())]);
    }

    #[test]
    fn take_returns_to_the_sessions_tab_whatever_happened() {
        assert_eq!(
            child_done(ChildThen::Take, exit(3)),
            [Effect::Error("mu take exited with exit status: 3".into()), Effect::OpenSessions]
        );
    }

    #[test]
    fn a_gateway_login_tells_the_host_then_refreshes_only_after_a_success() {
        let fx = child_done(ChildThen::GatewayLogin, exit(0));
        let [Effect::HostCall { name, next, .. }] = <[Effect; 1]>::try_from(fx).unwrap() else { panic!() };
        assert_eq!(name, GATEWAY_LOGIN_DONE);
        let fx = reply(next, Ok(Value::Null));
        assert!(matches!(&fx[..], [Effect::HostCall { name: REFRESH_SOURCE, .. }]));
        let next = Next::LoginDone { outcome: Err("the sign-in exited with 1".into()) };
        assert_eq!(reply(next, Ok(Value::Null)), [Effect::Error("the sign-in exited with 1".into())]);
    }

    #[test]
    fn argv_for_each_program() {
        let t = AttachTarget { command: "ssh h".into(), helper: Some("hp".into()), state_key: Some("k".into()) };
        let c = RunChild::attach(Path::new("/mu"), &t, ChildThen::Attach);
        let argv: Vec<_> = c.argv.iter().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(argv, ["/mu", "--attach", "ssh h", "--state-key", "k"]);
        assert_eq!(c.env, [("MU_ATTACH_HELPER".to_string(), "hp".to_string())]);
        let e = RunChild::editor("vi", Path::new("/p"), ChildThen::Take);
        assert_eq!(e.argv[2], "vi \"$1\"");
    }
}
