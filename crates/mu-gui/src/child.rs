//! Programs the window runs for the agent (`mu_front::child::RunChild`). `$VISUAL` runs on its own while the window
//! waits (its dock has Cancel); `$EDITOR` and a sign-in run in a pty in a terminal tile; with neither, the default
//! app opens the file. `Take` and `Attach` are sessions, not programs: the shell opens them through the bridge.
//! What an exit means is `child_done`'s; the window calls it with the status from `Running::events`.
use crate::ux;
use mu_base::events::PtyInput;
use mu_base::process::terminate_group;
use mu_base::pty;
use mu_common::paths::Home;
use mu_common::text::sh_quote;
use mu_front::child::{ChildThen, Effect, RunChild, child_done};
use mu_front::terminal::Terminal;
use std::ffi::OsString;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// `$VISUAL` and `$EDITOR` as the window reads them: a blank one is unset.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Editors {
    pub visual: Option<String>,
    pub editor: Option<String>,
}

impl Editors {
    pub fn from_env() -> Self {
        // gate: allow(swallowed-error) an unset or non-text variable is no editor, as for any program that reads it
        Self { visual: some_text(std::env::var("VISUAL").ok()), editor: some_text(std::env::var("EDITOR").ok()) }
    }
}

fn some_text(v: Option<String>) -> Option<String> {
    v.filter(|v| !v.trim().is_empty())
}

/// How a program runs in the window.
#[derive(Debug, PartialEq, Eq)]
pub enum Plan {
    /// `$VISUAL`, run with the file on its own; the window waits for it.
    Visual { program: String, argv: Vec<OsString> },
    /// A program that takes the keyboard: `$EDITOR`, or a sign-in. It runs in a pty shown in a tile.
    Terminal { program: String, argv: Vec<OsString> },
    /// The default app. `waits` when the open command returns only once the edit is over (`open -W` on macOS);
    /// `xdg-open` returns at once, so the window waits for Done.
    Default { argv: Vec<OsString>, waits: bool },
}

/// The strategy for `then` run with `argv`, or `None` for a session (Take, Attach) or an empty `argv`.
fn plan(then: &ChildThen, argv: &[OsString], editors: &Editors, macos: bool, line: Option<u32>) -> Option<Plan> {
    match then {
        ChildThen::Take | ChildThen::Attach => None,
        ChildThen::ComposerEdit(_) | ChildThen::DocEdit(_) | ChildThen::MemoryEdit(_) | ChildThen::OpenCopy(_) => {
            // `RunChild::editor` puts the file last.
            let file = PathBuf::from(argv.last()?);
            if let Some(visual) = &editors.visual {
                return Some(Plan::Visual { program: program_of(visual), argv: editor_argv(visual, &file, line) });
            }
            if let Some(editor) = &editors.editor {
                return Some(Plan::Terminal { program: program_of(editor), argv: editor_argv(editor, &file, line) });
            }
            Some(default_app(&file, macos))
        }
    }
}

/// A new private file holding `text`, in the temp dir (mode 0600), for a program to edit. The caller removes it.
pub fn private_file(text: &str) -> std::io::Result<PathBuf> {
    use std::io::Write;
    crate::guard::blocking("writing the private file for the editor");
    use std::os::unix::fs::OpenOptionsExt;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let path = std::env::temp_dir().join(format!("mu-edit-{}-{stamp}.md", std::process::id()));
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
    file.write_all(text.as_bytes())?;
    Ok(path)
}

fn editor_argv(editor: &str, file: &Path, line: Option<u32>) -> Vec<OsString> {
    let target = match (line, program_of(editor).as_str()) {
        (Some(n), "vi" | "vim" | "nvim" | "gvim" | "nano" | "emacs" | "emacsclient") => format!("+{n} \"$1\""),
        (Some(n), "code" | "code-insiders" | "codium") => format!("--goto \"$1:{n}\""),
        _ => "\"$1\"".to_owned(),
    };
    vec!["sh".into(), "-c".into(), format!("{editor} {target}").into(), "sh".into(), file.into()]
}

fn default_app(file: &Path, macos: bool) -> Plan {
    let argv = if macos {
        vec!["open".into(), "-W".into(), "-n".into(), "-t".into(), file.into()]
    } else {
        vec!["xdg-open".into(), file.into()]
    };
    Plan::Default { argv, waits: macos }
}

/// The program's name in a command line: its first word, without the directory.
fn program_of(command: &str) -> String {
    let word = command.split_whitespace().next().unwrap_or(command);
    Path::new(word).file_name().map_or_else(|| word.to_string(), |n| n.to_string_lossy().into_owned())
}

/// The window's view of a started program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// `$VISUAL`: the dock shows the line with Cancel.
    Visual,
    /// The default app: the dock shows the line with Done.
    Default,
    /// A pty: the tile shows its screen, and the dock is only the line.
    Terminal,
}

/// What `run` made of a program.
pub enum Started {
    /// `Take` and `Attach` are native session tiles, not programs: the agent list and the attach command open them.
    Native,
    /// It did not start: these are `child_done`'s effects for a run that failed.
    Failed(Vec<Effect>),
    Running(Box<Running>),
}

/// What a running program reports.
#[derive(Debug)]
pub enum ChildEvent {
    /// Terminal output: the text the screen takes in order.
    Output(String),
    /// The program ended, or the default app's edit was completed. Feed it to `child_done`.
    Exited(Result<ExitStatus, String>),
}

pub struct Running {
    pub mode: Mode,
    /// The dock's line: `Editing in vim…`, or `Editing in the default app`.
    pub line: String,
    /// The program's screen, in `Mode::Terminal`. Keys, pastes and resizes go to it.
    pub terminal: Option<Terminal>,
    /// Output, then `Exited` once.
    pub events: UnboundedReceiver<ChildEvent>,
    /// What the program's exit means: pass it to `child_done` with the status from `events`.
    pub then: ChildThen,
    input: UnboundedSender<PtyInput>,
    done: UnboundedSender<ChildEvent>,
}

impl Running {
    /// Cancel: kills the program (`Visual`, `Terminal`).
    pub fn cancel(&self) {
        ux::gone::send(self.input.send(PtyInput::Kill));
    }

    /// Done: completes the default app's edit now, whether or not the app has closed.
    pub fn done(&self) {
        tell(&self.done, ChildEvent::Exited(Ok(ExitStatus::from_raw(0))));
    }
}

/// Starts `run` for a window of `area` cells (width, height). A program that cannot start is reported as `Failed`.
pub fn run(home: &Home, run: RunChild, editors: &Editors, area: (usize, usize)) -> Started {
    run_at_line(home, run, editors, area, None)
}

pub fn run_at_line(home: &Home, run: RunChild, editors: &Editors, area: (usize, usize), line: Option<u32>) -> Started {
    let RunChild { argv, env, cwd, then } = run;
    if matches!(then, ChildThen::Take | ChildThen::Attach) {
        return Started::Native;
    }
    let Some(plan) = plan(&then, &argv, editors, cfg!(target_os = "macos"), line) else {
        let why = then.no_program().to_string();
        return Started::Failed(child_done(then, Err(why)));
    };
    let cwd = cwd.unwrap_or_else(crate::launch::start_dir);
    let (events_tx, events) = unbounded_channel();
    let (input_tx, input_rx) = unbounded_channel();
    let (line, mode, job, terminal) = match plan {
        Plan::Visual { program, argv } => {
            let job = Job::Command { home: home.clone(), argv, env, cwd, report: true };
            (format!("Editing in {program}…"), Mode::Visual, job, None)
        }
        Plan::Default { argv, waits } => {
            let job = Job::Command { home: home.clone(), argv, env, cwd, report: waits };
            ("Editing in the default app".to_string(), Mode::Default, job, None)
        }
        Plan::Terminal { program, argv } => {
            let command = argv.iter().map(|a| sh_quote(&a.to_string_lossy())).collect::<Vec<_>>().join(" ");
            let size = Terminal::size_for(area.0, area.1);
            let term = Terminal::new(program.clone(), input_tx.clone(), size);
            let env =
                env.into_iter().chain(home.profile().map(|p| ("MU_PROFILE".to_string(), p.to_string()))).collect();
            let job = Job::Pty { command, env, cwd, size };
            (format!("Editing in {program}…"), Mode::Terminal, job, Some(term))
        }
    };
    let done = events_tx.clone();
    let spawned = std::thread::Builder::new().name("mu-program".into()).spawn(move || work(job, input_rx, events_tx));
    if let Err(e) = spawned {
        return Started::Failed(child_done(then, Err(format!("cannot start the program: {e}"))));
    }
    Started::Running(Box::new(Running { mode, line, terminal, events, then, input: input_tx, done }))
}

/// Sends an event to the app. It fails only when the app's end is gone (the tile was closed), and then nobody wants it.
fn tell(out: &UnboundedSender<ChildEvent>, event: ChildEvent) {
    ux::gone::send(out.send(event));
}

enum Job {
    /// Run with no terminal. `report` sends the exit; without it the exit comes from `Running::done`.
    Command { home: Home, argv: Vec<OsString>, env: Vec<(String, String)>, cwd: PathBuf, report: bool },
    /// Run in a pty with its screen (`size`: columns, rows) reported as output.
    Pty { command: String, env: Vec<(String, String)>, cwd: PathBuf, size: (u16, u16) },
}

/// The thread a program runs on: its own current-thread runtime, so the pty and the child's exit stay on it. A send
/// to `out` fails only when the app's end is gone (the tile was closed), and then nobody wants what it carries.
fn work(job: Job, input: UnboundedReceiver<PtyInput>, out: UnboundedSender<ChildEvent>) {
    let rt = match mu_base::runtime::current_thread_runtime() {
        Ok(rt) => rt,
        Err(e) => {
            tell(&out, ChildEvent::Exited(Err(format!("cannot start the program's runtime: {e}"))));
            return;
        }
    };
    let mut input = input;
    rt.block_on(async move {
        match job {
            Job::Command { home, argv, env, cwd, report } => {
                command(&home, argv, env, cwd, report, &mut input, &out).await
            }
            Job::Pty { command: line, env, cwd, size } => pty_run(&line, env, cwd, size, &mut input, &out).await,
        }
    });
}

async fn command(
    home: &Home,
    argv: Vec<OsString>,
    env: Vec<(String, String)>,
    cwd: PathBuf,
    report: bool,
    input: &mut UnboundedReceiver<PtyInput>,
    out: &UnboundedSender<ChildEvent>,
) {
    let Some((program, args)) = argv.split_first() else {
        tell(out, ChildEvent::Exited(Err("no program to run".into())));
        return;
    };
    let mut cmd = home.tokio_command(program);
    // The window has no terminal to give the program: its streams go nowhere.
    // Its own group, so Cancel reaches what the shell started too.
    crate::launch::unmask(cmd.as_std_mut());
    cmd.args(args)
        .envs(env)
        .current_dir(cwd)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            tell(out, ChildEvent::Exited(Err(format!("cannot run {}: {e}", program.to_string_lossy()))));
            return;
        }
    };
    let status = wait_for(&mut child, input).await;
    if report {
        tell(out, ChildEvent::Exited(status.map_err(|e| e.to_string())));
    }
}

/// The child's status once it has exited. A `Kill` (Cancel) terminates its process group, which the child leads.
async fn wait_for(
    child: &mut tokio::process::Child,
    input: &mut UnboundedReceiver<PtyInput>,
) -> std::io::Result<ExitStatus> {
    let pgid = child.id().map(|p| p as i32);
    let mut open = true;
    loop {
        tokio::select! {
            status = child.wait() => return status,
            message = input.recv(), if open => match message {
                Some(PtyInput::Kill) => match pgid {
                    // gate: allow(destructive-without-confirmed) ends the editor or helper the app itself spawned, on the user's cancel
                    Some(pgid) => terminate_group(pgid).await,
                    None => {
                        // gate: allow(destructive-without-confirmed) ends the editor or helper the app itself spawned, on the user's cancel
                        ux::best_effort(child.start_kill());
                    }
                },
                Some(_) => {}
                None => open = false,
            },
        }
    }
}

async fn pty_run(
    command: &str,
    env: Vec<(String, String)>,
    cwd: PathBuf,
    size: (u16, u16),
    input: &mut UnboundedReceiver<PtyInput>,
    out: &UnboundedSender<ChildEvent>,
) {
    let env: Vec<(&str, String)> = env.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    // The window's profile is in `env` when it has one; the app's own (an inherited variable) is not the child's.
    let scrub = mu_common::paths::PROFILE_VARS;
    let pty::Pty { io, mut child } = match pty::spawn_without(command, &cwd, size.0, size.1, &env, &scrub) {
        Ok(p) => p,
        Err(e) => {
            tell(out, ChildEvent::Exited(Err(format!("cannot start the program: {e}"))));
            return;
        }
    };
    let mut buf = vec![0u8; 4096];
    let mut carry = Vec::new();
    let mut pending: Vec<u8> = Vec::new();
    let (mut eof, mut open) = (false, true);
    let status = loop {
        tokio::select! {
            read = io.read(&mut buf), if !eof => match read {
                Ok(n) if n > 0 => {
                    let text = decode(&mut carry, &buf[..n]);
                    if !text.is_empty() {
                        tell(out, ChildEvent::Output(text));
                    }
                }
                _ => eof = true,
            },
            written = io.write_some(&pending), if !pending.is_empty() => match written {
                Ok(n) => {
                    pending.drain(..n);
                }
                // gate: allow(swallowed-error) the pty is closed: the child is exiting and its status arrives next
                Err(_) => pending.clear(),
            },
            message = input.recv(), if open => match message {
                Some(PtyInput::Bytes(b)) => pending.extend(b),
                Some(PtyInput::Resize { cols, rows }) => io.resize(cols, rows),
                // gate: allow(destructive-without-confirmed) ends the editor or helper the app itself spawned, on the user's cancel
                Some(PtyInput::Kill) => terminate_group(io.pid()).await,
                None => open = false,
            },
            status = child.wait() => break status,
        }
    };
    // Drain any output still buffered in the PTY after the child exits (Linux returns EIO once empty).
    if !eof {
        loop {
            match tokio::time::timeout(std::time::Duration::from_millis(50), io.read(&mut buf)).await {
                Ok(Ok(n)) if n > 0 => {
                    let text = decode(&mut carry, &buf[..n]);
                    if !text.is_empty() {
                        tell(out, ChildEvent::Output(text));
                    }
                }
                _ => break,
            }
        }
    }
    tell(out, ChildEvent::Exited(status.map_err(|e| e.to_string())));
}

/// Appends `bytes` to `carry` and returns the text up to the last whole character; an incomplete tail waits in
/// `carry` for the next read. Invalid bytes become U+FFFD.
fn decode(carry: &mut Vec<u8>, bytes: &[u8]) -> String {
    carry.extend_from_slice(bytes);
    let cut = match std::str::from_utf8(carry) {
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        _ => carry.len(),
    };
    let tail = carry.split_off(cut);
    let text = String::from_utf8_lossy(carry).into_owned();
    *carry = tail;
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mu-gui-child-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A program that does what `body` says, as an executable shell script.
    fn script(dir: &Path, body: &str) -> String {
        let path = dir.join("fake-editor");
        mu_testutil::write_executable(&path, format!("#!/bin/sh\n{body}\n"));
        path.to_string_lossy().into_owned()
    }

    fn editors(visual: Option<&str>, editor: Option<&str>) -> Editors {
        Editors { visual: visual.map(Into::into), editor: editor.map(Into::into) }
    }

    fn composer(file: &Path) -> ChildThen {
        ChildThen::ComposerEdit(file.to_path_buf())
    }

    /// The program's next event, waiting at most 10 s: a hang fails the test instead of the job.
    fn next_event(run: &mut Running) -> Option<ChildEvent> {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match run.events.try_recv() {
                Ok(e) => return Some(e),
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => return None,
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                    assert!(std::time::Instant::now() < end, "timed out waiting for the program");
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
        }
    }

    /// The run's exit, once the output is drained.
    fn exit_of(run: &mut Running) -> Result<ExitStatus, String> {
        loop {
            match next_event(run) {
                Some(ChildEvent::Exited(status)) => return status,
                Some(ChildEvent::Output(_)) => {}
                None => panic!("the program ended without an exit"),
            }
        }
    }

    #[test]
    fn visual_wins_over_editor_and_names_the_program() {
        let file = Path::new("/tmp/draft.md");
        let argv = RunChild::editor("nano", file, composer(file)).argv;
        let p = plan(&composer(file), &argv, &editors(Some("/usr/bin/vim -f"), Some("nano")), false, None);
        assert_eq!(
            p,
            Some(Plan::Visual {
                program: "vim".into(),
                argv: vec!["sh".into(), "-c".into(), "/usr/bin/vim -f \"$1\"".into(), "sh".into(), file.into()],
            })
        );
    }

    #[test]
    fn file_locations_jump_to_the_line_in_supported_editors() {
        let path = Path::new("/tmp/a file.rs");
        for (editor, command) in
            [("nvim", "nvim +42 \"$1\""), ("code --wait", "code --wait --goto \"$1:42\""), ("custom", "custom \"$1\"")]
        {
            let argv = editor_argv(editor, path, Some(42));
            assert_eq!(argv[2], command);
            assert_eq!(argv[4], path.as_os_str());
        }
    }

    #[test]
    fn with_no_editor_the_default_app_opens_the_file() {
        let file = Path::new("/tmp/draft.md");
        let argv = RunChild::editor("vi", file, composer(file)).argv;
        let mac = plan(&composer(file), &argv, &editors(None, None), true, None);
        assert_eq!(
            mac,
            Some(Plan::Default {
                argv: vec!["open".into(), "-W".into(), "-n".into(), "-t".into(), file.into()],
                waits: true,
            })
        );
        let linux = plan(&composer(file), &argv, &editors(None, None), false, None);
        assert_eq!(linux, Some(Plan::Default { argv: vec!["xdg-open".into(), file.into()], waits: false }));
    }

    #[test]
    fn a_blank_editor_variable_is_unset_and_sessions_are_not_programs() {
        assert_eq!(some_text(Some("  ".into())), None);
        assert_eq!(some_text(Some("vi".into())), Some("vi".into()));
        let file = Path::new("/tmp/x");
        assert_eq!(plan(&ChildThen::Take, &[], &Editors::default(), false, None), None);
        let argv = RunChild::editor("vi", file, composer(file)).argv;
        assert_eq!(
            plan(&composer(file), &argv[..0], &Editors::default(), false, None),
            None,
            "an empty argv runs nothing"
        );
    }

    #[test]
    fn a_split_character_waits_for_its_last_bytes() {
        let mut carry = Vec::new();
        assert_eq!(decode(&mut carry, &[0xe6, 0x97]), "");
        assert_eq!(decode(&mut carry, &[0xa5, b'x']), "日x");
        assert!(carry.is_empty());
        assert_eq!(decode(&mut carry, &[0xff, b'a']), "\u{fffd}a");
    }

    #[test]
    fn take_and_attach_are_sessions_for_the_shell() {
        let started = run(
            &Home::from_env(),
            RunChild::take(Path::new("/mu"), Path::new("/s/a.jsonl")),
            &Editors::default(),
            (80, 24),
        );
        assert!(matches!(started, Started::Native));
    }

    #[test]
    fn a_program_with_nothing_to_run_fails_through_child_done() {
        let dir = scratch("nothing");
        let file = dir.join("draft.md");
        std::fs::write(&file, "x").unwrap();
        let started = run(
            &Home::from_env(),
            RunChild { argv: Vec::new(), env: Vec::new(), cwd: None, then: composer(&file) },
            &Editors::default(),
            (80, 24),
        );
        let Started::Failed(fx) = started else { panic!("a program with no argv must fail") };
        assert_eq!(fx, [Effect::Error("editor failed: no program to run".into())]);
        assert!(!file.exists(), "child_done removes the composer's file");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_visual_editor_edits_the_file_while_the_window_waits() {
        let dir = scratch("visual");
        let file = dir.join("draft.md");
        std::fs::write(&file, "before").unwrap();
        let visual = script(&dir, "printf edited > \"$1\"");
        let argv = RunChild::editor("vi", &file, composer(&file)).argv;
        let Started::Running(mut run) = run(
            &Home::from_env(),
            RunChild { argv, env: Vec::new(), cwd: None, then: composer(&file) },
            &editors(Some(&visual), None),
            (80, 24),
        ) else {
            panic!("the editor should run")
        };
        assert_eq!((run.mode, run.line.as_str()), (Mode::Visual, "Editing in fake-editor…"));
        let status = exit_of(&mut run);
        assert!(status.as_ref().is_ok_and(ExitStatus::success), "{status:?}");
        assert_eq!(child_done(run.then, status), [Effect::SetComposer("edited".into())]);
        assert!(!file.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cancel_kills_a_visual_editor() {
        let dir = scratch("cancel");
        let file = dir.join("draft.md");
        std::fs::write(&file, "before").unwrap();
        let visual = script(&dir, "sleep 20");
        let argv = RunChild::editor("vi", &file, composer(&file)).argv;
        let Started::Running(mut run) = run(
            &Home::from_env(),
            RunChild { argv, env: Vec::new(), cwd: None, then: composer(&file) },
            &editors(Some(&visual), None),
            (80, 24),
        ) else {
            panic!("the editor should run")
        };
        run.cancel();
        let status = exit_of(&mut run);
        assert!(status.is_ok_and(|s| !s.success()), "a killed editor did not succeed");
        assert!(child_done(run.then, Ok(ExitStatus::from_raw(9))).is_empty(), "a cancelled edit changes nothing");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_editor_in_a_pty_shows_its_output_and_exits() {
        let dir = scratch("pty");
        let file = dir.join("draft.md");
        std::fs::write(&file, "before").unwrap();
        let editor = script(&dir, "echo opened-in-pty");
        let argv = RunChild::editor("vi", &file, composer(&file)).argv;
        let Started::Running(mut run) = run(
            &Home::from_env(),
            RunChild { argv, env: Vec::new(), cwd: None, then: composer(&file) },
            &editors(None, Some(&editor)),
            (80, 24),
        ) else {
            panic!("the editor should run")
        };
        assert_eq!(run.mode, Mode::Terminal);
        let mut said = String::new();
        let status = loop {
            match next_event(&mut run) {
                Some(ChildEvent::Output(t)) => said.push_str(&t),
                Some(ChildEvent::Exited(s)) => break s,
                None => panic!("no exit"),
            }
        };
        assert!(said.contains("opened-in-pty"), "{said:?}");
        assert!(status.is_ok_and(|s| s.success()));
        let _ = std::fs::remove_dir_all(dir);
    }
}
