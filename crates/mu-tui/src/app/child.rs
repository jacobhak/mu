//! Programs that take the terminal while they run: `$EDITOR`, `mu take`, `mu --attach` and a gateway
//! sign-in. The terminal is handed over, and the screen is redrawn when the program exits; what each
//! exit means is `mu_front::child`.

use super::ui_msgs::UiMsg;
use super::*;
use crate::host::plans::{READ_FILE, ReadFile};
use crate::term::term;

use crate::host::sessions::AttachTarget;
use mu_common::text::sh_quote as quote;
use mu_front::attach::bridge;
use mu_front::child::{Effect as ChildEffect, child_done, reply as child_reply};

pub(super) use mu_front::child::{ChildThen, HostEdit, RunChild};

impl App {
    /// Hands the terminal to a child that runs on a blocking thread, so the agent, plugins and
    /// timers keep running. Input reading and drawing pause until `ChildDone` arrives.
    pub(super) fn start_child(&mut self, run: RunChild) {
        if self.screen.child_busy {
            return self.notice("another program already has the terminal");
        }
        let committed = std::mem::take(&mut self.agent.tr.pending);
        let images = std::mem::take(&mut self.agent.tr.images);
        let _ = self.screen.renderer.draw(&committed, &images, &[], (0, 0));
        let _ = self.screen.renderer.finish();
        let _ = term::suspend();
        self.clear_presence();
        self.screen.child_busy = true;
        let tx = self.ui_tx.clone();
        let (job, then) = run_job(run);
        tokio::task::spawn_local(async move {
            let status = match tokio::task::spawn_blocking(job).await {
                Ok(r) => r.map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send(UiMsg::ChildDone { then, status });
        });
    }

    pub(super) fn on_child_done(&mut self, then: ChildThen, status: Result<std::process::ExitStatus, String>) {
        let _ = term::resume();
        self.screen.child_busy = false;
        self.screen.dirty = true;
        self.run_child_effects(child_done(then, status));
    }

    fn run_child_effects(&mut self, fx: Vec<ChildEffect>) {
        for e in fx {
            match e {
                ChildEffect::Notice(t) => self.notice(&t),
                ChildEffect::Error(t) => self.error(&t),
                ChildEffect::SetComposer(t) => self.prompt.composer.set_text(&t),
                ChildEffect::OpenSessions => self.open_sessions(),
                ChildEffect::SetReview(text) => {
                    if let Some(Overlay::Review { review, .. }) = &mut self.dialogs.shown {
                        review.set_content(text);
                    }
                }
                ChildEffect::HostCall { name, args, next } => {
                    self.host_call(name, &args, move |app, r: Result<serde_json::Value, String>| {
                        app.run_child_effects(child_reply(next, r));
                    });
                }
            }
        }
    }

    /// Edits a file of the host in `$EDITOR` here: the host sends the text, the editor works on a
    /// private temp copy, and a successful exit writes the changed text back to the host.
    pub(super) fn edit_host_file(
        &mut self,
        host: PathBuf,
        missing_ok: bool,
        what: &'static str,
        then: fn(HostEdit) -> ChildThen,
    ) {
        let args = ReadFile { path: host.clone(), missing_ok };
        self.host_call(READ_FILE, &args, move |app, r: Result<String, String>| {
            let before = match r {
                Ok(t) => t,
                Err(e) => return app.error(&format!("cannot read {what}: {e}")),
            };
            if app.screen.child_busy {
                return app.notice("another program already has the terminal");
            }
            let tmp = match private_temp_file(&before) {
                Ok(p) => p,
                Err(e) => return app.error(&format!("cannot create temp file: {e}")),
            };
            app.run_editor(&tmp.clone(), then(HostEdit { host, tmp, before }));
        });
    }

    /// Runs `$VISUAL`/`$EDITOR` on `path` with the terminal handed over.
    pub(super) fn run_editor(&mut self, path: &std::path::Path, then: ChildThen) {
        let editor = std::env::var("VISUAL").or_else(|_| std::env::var("EDITOR")).unwrap_or_else(|_| "vi".into());
        self.start_child(RunChild::editor(&editor, path, then));
    }

    pub(super) fn edit_external(&mut self) {
        let path = match private_temp_file(&self.prompt.composer.text()) {
            Ok(p) => p,
            Err(e) => return self.error(&format!("cannot create temp file: {e}")),
        };
        self.run_editor(&path.clone(), ChildThen::ComposerEdit(path));
    }

    /// Hands the terminal to `mu take <session>`, then comes back to the Sessions tab.
    pub(super) fn take_session(&mut self, path: PathBuf) {
        let exe = match mu_common::paths::self_exe() {
            Ok(e) => e,
            Err(e) => return self.error(&format!("cannot locate mu: {e}")),
        };
        if self.host.is_remote() {
            return self.take_remote(path, exe);
        }
        let mut child = RunChild::take(&exe, &path);
        if let Some(max) = self.pick_context_limit.take() {
            child.argv.extend(["--context-limit".into(), if max { "max" } else { "reset" }.into()]);
        }
        self.start_child(child);
    }

    /// Hands the terminal to `mu --attach COMMAND`, then comes back to the Sessions tab.
    pub(super) fn attach_session(&mut self, target: AttachTarget) {
        let exe = match mu_common::paths::self_exe() {
            Ok(e) => e,
            Err(e) => return self.error(&format!("cannot locate mu: {e}")),
        };
        self.start_child(RunChild::attach(&exe, &target, ChildThen::Attach));
    }

    /// Takes over a `-p` run beside a remote host. The agent stops the run and starts an agent on its session;
    /// this side opens a tunnel to that agent, serves it on a private socket and runs a nested client on
    /// that socket with the terminal, as `mu take` runs a nested mu locally. The first session is back when
    /// it ends.
    fn take_remote(&mut self, path: PathBuf, exe: PathBuf) {
        self.notice("taking the session over on the host: a running `mu -p` is stopped after its current step…");
        self.host_call(
            "take",
            &serde_json::json!({ "path": path }),
            move |app, r: Result<serde_json::Value, String>| {
                let session = match r {
                    Ok(v) => v["session"].as_str().unwrap_or_default().to_string(),
                    Err(e) => return app.error(&format!("cannot take the session over: {e}")),
                };
                let tunnel = match app.host.tunnel(&session) {
                    Ok(t) => t,
                    Err(e) => return app.error(&format!("cannot reach the agent: {e}")),
                };
                let bound = private_socket_dir().and_then(|dir| {
                    let sock = dir.join("take.sock");
                    tokio::net::UnixListener::bind(&sock).map(|l| (l, sock)).inspect_err(|_| {
                        let _ = std::fs::remove_dir_all(&dir);
                    })
                });
                let (listener, sock) = match bound {
                    Ok(b) => b,
                    Err(e) => {
                        tunnel.close();
                        return app.error(&format!("cannot listen for the nested client: {e}"));
                    }
                };
                tokio::task::spawn_local(bridge(listener, tunnel, sock.clone()));
                let command =
                    format!("{} attach --socket {}", quote(&exe.to_string_lossy()), quote(&sock.to_string_lossy()));
                let target = AttachTarget { command, helper: None, state_key: None };
                app.start_child(RunChild::attach(&exe, &target, ChildThen::Take));
            },
        );
    }
}

type Job = Box<dyn FnOnce() -> std::io::Result<std::process::ExitStatus> + Send>;

/// The blocking job that runs the program, and what is left of `run` for when it exits.
pub(super) fn run_job(run: RunChild) -> (Job, ChildThen) {
    let RunChild { argv, env, cwd, then } = run;
    let ctrl_c = then.ctrl_c_to_child();
    let no_program = then.no_program();
    let job = move || {
        let Some((program, args)) = argv.split_first() else {
            return Err(std::io::Error::other(no_program));
        };
        let mut cmd = std::process::Command::new(program);
        cmd.args(args).envs(env.iter().cloned());
        if let Some(cwd) = &cwd {
            cmd.current_dir(cwd);
        }
        run_program(cmd, ctrl_c)
    };
    (Box::new(job), then)
}

/// Runs `cmd` on the terminal; with `ctrl_c_to_child`, Ctrl-C reaches it and not this mu.
fn run_program(mut cmd: std::process::Command, ctrl_c_to_child: bool) -> std::io::Result<std::process::ExitStatus> {
    extern "C" fn noop(_: libc::c_int) {}
    if ctrl_c_to_child {
        // SAFETY: installs a no-op handler; restored to the default below.
        unsafe { libc::signal(libc::SIGINT, noop as extern "C" fn(libc::c_int) as libc::sighandler_t) };
    }
    let status = cmd.status();
    if ctrl_c_to_child {
        // SAFETY: back to the default disposition.
        unsafe { libc::signal(libc::SIGINT, libc::SIG_DFL) };
    }
    status
}

/// A fresh directory only this user can enter (0700), for the socket of a take-over's nested client.
fn private_socket_dir() -> std::io::Result<PathBuf> {
    private_dir("mu-take")
}

/// A fresh directory only this user can enter (0700), named `<prefix>-<8 hex>`, in `$XDG_RUNTIME_DIR` or the temp dir.
pub(super) fn private_dir(prefix: &str) -> std::io::Result<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|d| d.is_dir())
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join(format!("{prefix}-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
    mu_common::fs::create_private_dir(&dir)?;
    Ok(dir)
}

/// Creates a new file (`O_EXCL`, mode 0600, random name) in `$XDG_RUNTIME_DIR` or the temp dir.
fn private_temp_file(content: &str) -> std::io::Result<PathBuf> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|d| d.is_dir())
        .unwrap_or_else(std::env::temp_dir);
    let path = dir.join(format!("mu-edit-{}.md", uuid::Uuid::new_v4().simple()));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
    f.write_all(content.as_bytes())?;
    Ok(path)
}

#[cfg(test)]
mod then_pinned;

#[cfg(test)]
mod remote_program_tests {
    use super::*;
    use crate::app::keys::tests::{in_local, test_app_with_commands};
    use crate::host::{Answer, Host, HostInfo, Pushed};
    use serde_json::Value;
    use std::cell::RefCell;

    /// A host on "another machine": it records every call.
    struct Remote {
        info: HostInfo,
        calls: Rc<RefCell<Vec<(String, Value)>>>,
    }

    impl Host for Remote {
        fn info(&self) -> &HostInfo {
            &self.info
        }

        fn is_remote(&self) -> bool {
            true
        }

        fn call(&self, name: &str, args: Value) -> Answer {
            self.calls.borrow_mut().push((name.to_string(), args));
            Answer::Ready(Ok(Value::Null))
        }

        fn pushed(&self) -> Option<tokio::sync::mpsc::UnboundedReceiver<Pushed>> {
            None
        }
    }

    #[test]
    fn taking_a_session_over_beside_a_remote_host_asks_the_host_to_take_it() {
        let (mut app, _cmds) = test_app_with_commands(std::env::temp_dir().join("mu-remote-program-history"));
        let calls = Rc::new(RefCell::new(Vec::new()));
        app.host = Rc::new(Remote { info: HostInfo::default(), calls: calls.clone() });
        in_local(async {
            app.take_session("/s/a_b.jsonl".into());
            let (name, args) = calls.borrow()[0].clone();
            assert_eq!((name.as_str(), &args["path"]), ("take", &serde_json::json!("/s/a_b.jsonl")));
            assert!(!app.screen.child_busy, "the terminal stays with this UI until the host has answered");
        });
    }
}

#[cfg(test)]
mod host_edit_tests {
    use super::*;
    use crate::app::keys::tests::{in_local, test_app_with_commands, transcript_text};
    use crate::host::plans::{WRITE_FILE, WriteFile};
    use crate::host::{Deferred, local::LocalHost};
    use std::os::unix::process::ExitStatusExt;
    use std::time::Duration;

    fn scratch(text: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("mu-host-edit-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("plan.md");
        std::fs::write(&file, text).unwrap();
        (dir, file)
    }

    /// Runs `ask` on an app with the local host, then on one wrapped in `Deferred`, pumping the
    /// replies until `settled` holds; returns each transcript.
    fn both_hosts(ask: impl Fn(&mut App), settled: impl Fn(&App) -> bool) -> (String, String) {
        let mut said = Vec::new();
        for deferred in [false, true] {
            let (mut app, _cmds) = test_app_with_commands(std::env::temp_dir().join("mu-host-edit-history"));
            let (ui_tx, mut ui_rx) = tokio::sync::mpsc::unbounded_channel();
            app.ui_tx = ui_tx;
            if deferred {
                app.host = Rc::new(Deferred(LocalHost::new(
                    app.services.providers.clone(),
                    app.ctx.clone(),
                    app.plugins.clone(),
                    app.cwd.clone(),
                )));
            }
            in_local(async {
                ask(&mut app);
                while !settled(&app) {
                    let m = tokio::time::timeout(Duration::from_secs(5), ui_rx.recv()).await.unwrap().unwrap();
                    app.on_ui(m);
                }
            });
            said.push(transcript_text(&app));
        }
        (said.remove(0), said.remove(0))
    }

    #[test]
    fn a_file_the_host_did_not_hand_out_is_refused_and_left_alone() {
        let (dir, file) = scratch("secret");
        let (now, later) = both_hosts(
            |app| app.edit_host_file(file.clone(), false, "plan", ChildThen::DocEdit),
            |app| transcript_text(app).contains("cannot read plan"),
        );
        assert!(now.contains("cannot read plan: ") && now.contains("not a file the host offered"), "{now}");
        assert_eq!(now, later);
        let (now, later) = both_hosts(
            |app| {
                let args = WriteFile { path: file.clone(), text: "overwritten".into() };
                app.host_call(WRITE_FILE, &args, |app, r: Result<(), String>| app.notice(&r.unwrap_err()));
            },
            |app| transcript_text(app).contains("not a file"),
        );
        assert!(now.contains("not a file the host offered"), "{now}");
        assert_eq!(now, later);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "secret");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_handed_out_file_reads_and_a_missing_one_reads_empty_only_when_asked() {
        let (dir, file) = scratch("the plan");
        let absent = dir.join("absent.md");
        let read = |path: PathBuf, missing_ok: bool| {
            let (file, absent) = (file.clone(), absent.clone());
            both_hosts(
                move |app| {
                    app.host.hand_out(&file);
                    app.host.hand_out(&absent);
                    let args = ReadFile { path: path.clone(), missing_ok };
                    app.host_call(READ_FILE, &args, |app, r: Result<String, String>| {
                        app.notice(&format!("{r:?}"));
                    });
                },
                |app| transcript_text(app).contains("Ok(") || transcript_text(app).contains("Err("),
            )
        };
        let (now, later) = read(file.clone(), false);
        assert!(now.contains("Ok(\"the plan\")"), "{now}");
        assert_eq!(now, later);
        let (now, later) = read(absent.clone(), true);
        assert!(now.contains("Ok(\"\")"), "{now}");
        assert_eq!(now, later);
        let (now, later) = read(absent.clone(), false);
        assert!(now.contains("Err("), "{now}");
        assert_eq!(now, later);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_successful_edit_is_written_back_and_other_outcomes_are_not() {
        let (dir, file) = scratch("before");
        let run = |code: i32, text: &'static str, written: &'static str| {
            let (file, watched) = (file.clone(), file.clone());
            both_hosts(
                move |app| {
                    app.host.hand_out(&file);
                    std::fs::write(&file, "before").unwrap();
                    let tmp = private_temp_file(text).unwrap();
                    let status = std::process::ExitStatus::from_raw(code << 8);
                    let edit = HostEdit { host: file.clone(), tmp: tmp.clone(), before: "before".into() };
                    app.on_child_done(ChildThen::MemoryEdit(edit), Ok(status));
                    assert!(!tmp.exists(), "the temp copy is removed");
                },
                move |_| std::fs::read_to_string(&watched).unwrap() == written,
            )
        };
        let (now, later) = run(0, "after", "after");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "after");
        assert_eq!(now, later);
        let (now, later) = run(1, "failed", "before");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "before", "a failed editor writes nothing");
        assert_eq!(now, later);
        run(0, "before", "before");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "before", "an unchanged text is not written back");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod temp_tests {
    #[test]
    fn temp_file_is_private_and_unique() {
        use std::os::unix::fs::PermissionsExt;
        let a = super::private_temp_file("x").unwrap();
        let b = super::private_temp_file("y").unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::metadata(&a).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = (std::fs::remove_file(a), std::fs::remove_file(b));
    }
}

#[cfg(test)]
mod take_socket_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_take_over_socket_lives_in_a_private_dir_that_the_bridge_removes() {
        let dir = mu_common::fs::with_umask(0, private_socket_dir).unwrap();
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        let sock = dir.join("take.sock");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let listener = tokio::net::UnixListener::bind(&sock).unwrap();
            let (out, _out_rx) = tokio::sync::mpsc::unbounded_channel();
            let (_tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let tunnel = crate::host::Tunnel::new(1, out, rx);
            let client = tokio::net::UnixStream::connect(&sock).await.unwrap();
            drop(client);
            bridge(listener, tunnel, sock.clone()).await;
        });
        assert!(!dir.exists(), "the socket and its directory are gone");
    }
}

#[cfg(test)]
mod child_busy_tests {
    use super::*;
    use crate::app::keys::tests::test_app_with_commands;
    use std::io::Write;
    use std::os::unix::process::ExitStatusExt;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);

    impl Write for Sink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn dirty_screen_does_not_want_draw_or_clear_while_child_owns_terminal() {
        let (mut app, _cmds) = test_app_with_commands(std::env::temp_dir().join("mu-child-busy-history"));
        let sink = Sink::default();
        app.screen.renderer = Renderer::fixed(sink.clone(), (80, 24));
        app.screen.child_busy = true;
        app.screen.dirty = true;
        assert!(!app.screen.wants_draw(), "frame timer must stay off while a child owns the terminal");

        app.on_agent(AgentEvent::Replay(true));
        assert!(sink.0.lock().unwrap().is_empty(), "replay must not clear the child's terminal");
        assert!(!app.screen.wants_draw());

        app.on_child_done(ChildThen::Attach, Ok(std::process::ExitStatus::from_raw(0)));
        assert!(!app.screen.child_busy);
        assert!(app.screen.wants_draw(), "screen redraws once the child exits");
    }
}
