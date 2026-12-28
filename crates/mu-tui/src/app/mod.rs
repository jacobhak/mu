//! The TUI's event loop and the state it runs on. The method groups live in the sibling files:
//! `agent` (mu-front's agent-event reducer: its lines, live rows and effects), `ui_msgs`
//! (results of background work and the tick),
//! `slash` (what the composer submits), `commands` (the table of built-in slash commands),
//! `schedule` (prompts sent at a later time), `pickers` (overlays), `child` (programs that take the
//! terminal), `keys` (input routing and API keys),
//! `mcp` (`/mcp`), `memory` (`/memory`), `model_sets` (`/modelset`), `custom_providers` (the
//! custom-endpoint panel), and `services` (the writes that leave the screen: config, stored keys,
//! MCP definitions, session control).

mod agent;
mod chatgpt;
mod child;
mod cold;
mod commands;
mod context_trust;
mod custom_providers;
#[cfg(test)]
mod flow_pins;
mod gateway_login;
mod github;
mod hostcall;
mod keys;
mod lifecycle;
mod mcp;
mod mcp_login;
mod memory;
mod model_sets;
mod move_session;
mod onboarding;
#[cfg(test)]
mod onboarding_tests;
mod open;
mod pickers;
mod schedule;
#[cfg(test)]
mod services;
mod slash;
#[cfg(test)]
mod transcript_golden;
mod transfer;
mod ui_msgs;
mod usage;
mod web;

use self::agent::Agent;
pub(crate) use self::agent::HistoryRender;
pub use self::commands::interactive_reference;
pub(crate) use self::commands::{command_entries, is_builtin};
pub use self::move_session::MoveRequest;
#[cfg(test)]
use self::services::Services;
pub(crate) use self::slash::custom_completion_ids;
use self::ui_msgs::UiMsg;
use crate::chat::composer::Composer;
use crate::host::completion::{self, Completions, Expanded, PluginRow, SkillRow};
use crate::host::schedule::Schedule;
use crate::host::startup::{self, ImportOffer, Startup, UntrustedFile};
use crate::host::{self, Host};
use crate::keymap;
use crate::render::Renderer;
use crate::status;
use crate::term::input::{self, Input};
use crate::term::term::{self, Term};
use crate::text::line::{Line, dim, line_text, span, styled};
use crate::theme::{self, Role};
use crate::widgets::complete::Entry;
use crate::widgets::overlay::Overlay;
use crossterm::event::Event;
use mu_base::events::{AgentEvent, Command, StatusSnapshot};
use mu_base::message::UserInput;
use mu_base::text::truncate_text as trunc;
use mu_common::paths;
use mu_front::agent_view::AgentView;
use mu_front::block::{Block, NoticeTone};
use mu_front::dialogs::Dialogs;
#[cfg(test)]
use mu_front::flow::web::Flow as WebFlow;
use mu_front::flow::{Effect, FlowSlot, Screen as FlowScreen, Tag as FlowTag};
use mu_front::mcp::wizard::Wizard;
#[cfg(test)]
use mu_tools::context::Context;
#[cfg(test)]
use mu_tools::plugin::host::PluginHost;
use serde_json::json;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
const FRAME: Duration = Duration::from_millis(33);
/// Shown under whatever the screen holds while the first Ctrl-C waits for the second.
const CTRL_C_HINT: &str = "  (press Ctrl-C again to exit)";
/// The composer's placeholder while another connection controls the session.
const OBSERVING_HINT: &str = "watching · this agent is older: restart it to send from here";
/// The footer segments that describe this terminal rather than a session.
const COLD_STATUS: &[&str] = &["pi", "mode", "path", "git"];

pub struct AppInit {
    /// Where the host's state is: this process (`host::local::LocalHost`) or a remote one.
    pub host: Rc<dyn Host>,
    pub schedule: Schedule,
    /// The source configured by the launcher: `local`, a named remote, or `None` for an arbitrary attach.
    pub move_source: Option<String>,
    pub cmd_tx: UnboundedSender<Command>,
    pub ev_rx: UnboundedReceiver<AgentEvent>,
    pub notice_rx: UnboundedReceiver<String>,
    pub cwd: PathBuf,
    pub pick_session: bool,
    /// `--context-limit` for the session selected at startup.
    pub pick_context_limit: Option<bool>,
    /// A dormant session to show for reading; the first message claims it.
    pub view: Option<PathBuf>,
    pub theme: mu_base::config::MuTheme,
    pub keys: mu_base::config::MuKeys,
    /// Ring the terminal when your turn ends with nothing running in the background, or when a
    /// running turn needs you: a question, an approval or a plan review, whoever started it (omp's
    /// `completion.notify`).
    pub notify: bool,
    /// Which events ring (`[notify]`, or `[bell]` without one); `notify` off silences all of them.
    pub switches: mu_base::config::MuNotify,
    /// `hide_thinking_block`, `smooth_streaming` and the `[status]` levels: they describe this
    /// terminal, so they come from the client's own config, not from the host.
    pub hide_thinking: bool,
    pub smooth_streaming: bool,
    /// `[display]`: the initial fold and where long blocks are cut off.
    pub display: mu_base::config::MuDisplay,
    pub status_levels: mu_base::config::MuStatus,
    /// `[display] hyperlinks`: write URLs as OSC 8 links.
    pub hyperlinks: bool,
    /// `[github] enabled`: read pull requests and link references in the transcript.
    pub github: bool,
}

pub enum RunOutcome {
    Exit(i32),
    /// The source acknowledged exit and the TUI has released the terminal.
    Move(MoveRequest),
}

struct App {
    agent: Agent,
    host: Rc<dyn Host>,
    /// The tests' way to the objects the host answers from, to set them up and to check what was written.
    #[cfg(test)]
    services: Services,
    link: Link,
    #[cfg(test)]
    ctx: Rc<Context>,
    #[cfg(test)]
    plugins: Rc<PluginHost>,
    ui_tx: UnboundedSender<UiMsg>,
    cwd: PathBuf,
    /// The bindings every key handler and hint reads.
    keys: crate::keymap::Keymap,
    screen: Screen,
    prompt: Prompt,
    /// The dialog on screen, those queued behind an approval, ask or plan review, and the tool
    /// calls waiting for approval (one is on screen at a time).
    dialogs: Dialogs<Overlay>,
    /// Prompts that go out later; see `schedule`.
    schedule: Schedule,
    flows: Flows,
    onboarding: onboarding::Onboarding,
    quitting: bool,
    move_home: paths::Home,
    move_checking: bool,
    move_source: Option<String>,
    move_exit: Option<(MoveRequest, Instant)>,
    /// The session file whose membership was last looked at on opening.
    seen_session: Option<String>,
    /// Whether the session on screen was last known to be archived.
    membership: Option<(mu_base::lifecycle::SessionId, bool)>,
    /// The session this client's own lifecycle request is out for: its reply says what changed.
    acting: Option<mu_base::lifecycle::SessionId>,
    /// The dormant conversation on screen, which is not the agent's session.
    cold: Option<cold::Cold>,
    /// Tells a late page or claim answer of another cold view's.
    cold_reads: u64,
    /// The start-up picker is open: `mu --resume` takes the session it picks.
    startup_pick: bool,
    /// Consumed once, after resume or when launching a local `mu take`.
    pick_context_limit: Option<bool>,
    /// The first Ctrl-C was pressed: the next one exits, whatever the screen holds.
    ctrl_c_armed: bool,
    /// Copies of host files made by `/open`, removed when mu exits.
    opened: open::Opened,
    /// Ports forwarded here for the jobs that listen on them; removed with the job or at exit.
    forwards: transfer::Forwards,
    github: github::Github,
    github_resub: bool,
    client_cfg: ClientConfig,
}

#[derive(Default)]
pub(super) struct ClientConfig {
    theme: mu_base::config::MuTheme,
    keys: mu_base::config::MuKeys,
    notify: bool,
    switches: mu_base::config::MuNotify,
    hide_thinking: bool,
    smooth_streaming: bool,
    display: mu_base::config::MuDisplay,
    status_levels: mu_base::config::MuStatus,
    hyperlinks: bool,
    github: bool,
}

/// `run` is never called by a test, which builds its `App` and the handles itself.
#[cfg(test)]
fn test_handles() -> (Services, Rc<Context>, Rc<PluginHost>) {
    unreachable!("the tests build their own App")
}

/// The channels to the agent.
struct Link {
    cmd_tx: UnboundedSender<Command>,
}

/// The terminal: what is drawn, when, and whether a child program owns it.
struct Screen {
    renderer: Renderer,
    last_draw: Instant,
    /// Something changed that needs a redraw.
    dirty: bool,
    /// A child process (editor, `mu take`) owns the terminal: no drawing and no input reading
    /// until it exits, but agent and plugin tasks keep running.
    child_busy: bool,
    started: Instant,
    status_levels: mu_base::config::MuStatus,
    notify: bool,
}

impl Screen {
    /// Whether a redraw is pending and this process currently owns the terminal. Both the draw
    /// check and the frame-rate timer share this gate so `sleep_until(last_draw + FRAME)` does
    /// not spin while a child owns the terminal.
    fn wants_draw(&self) -> bool {
        self.dirty && !self.child_busy
    }
}

/// The composer, its completion list, the prediction asked for, and input held back while a key
/// is typed.
struct Prompt {
    composer: Composer,
    commands: Vec<Entry>,
    /// Ghost-text prediction is on (the host's setting, told at start-up).
    predict: bool,
    ghost_seq: u64,
    ghost_asked: String,
    /// The `/cd` argument whose directories were asked for, and the number of that ask.
    dirs_asked: Option<String>,
    dirs_seq: u64,
    /// When the agents offered to `/agents` and `/remote` completion were last asked for, and whether an ask is out.
    agents_asked: Option<Instant>,
    agents_busy: bool,
    /// Queued inputs that could not go back into the composer while a key was typed.
    held_back: Vec<UserInput>,
}

/// Multi-step interactions that take over input.
struct Flows {
    model_request_seq: u64,
    pick_deliver: bool,
    active: FlowSlot,
    dependencies: Option<mu_front::flow::dependencies::Flow>,
    dependency_seq: u64,
    login_seq: u64,
    /// The `web_search` call that waits for a `/web` setup to end.
    web_waiter: Option<tokio::sync::oneshot::Sender<bool>>,
    /// Tells a late `/web` answer from another setup's.
    web_seq: u64,
    key_flow_seq: u64,
    /// Tells a late sign-in result from another's.
    chatgpt_seq: u64,
    gateway_seq: u64,
    /// Tells a late MCP sign-in result from another's.
    mcp_login_seq: u64,
    /// Tells a late `/mcp add` answer from another's.
    mcp_seq: u64,
    /// Tells a late custom-endpoint answer from another's.
    custom_wizard_seq: u64,
}

impl Flows {
    /// The `/mcp add` wizard while it runs; the composer's lines are its answers.
    fn mcp(&self) -> Option<&Wizard> {
        self.active.mcp_wizard()
    }

    fn key(&self) -> Option<&mu_front::flow::key::Flow> {
        self.active.key()
    }

    fn chatgpt(&self) -> Option<&mu_front::flow::chatgpt::Flow> {
        self.active.chatgpt()
    }

    fn mcp_login(&self) -> Option<&mu_front::flow::mcp_login::Flow> {
        self.active.mcp_login()
    }

    #[cfg(test)]
    fn web(&self) -> Option<&WebFlow> {
        self.active.web()
    }

    fn custom(&self) -> Option<&mu_front::flow::custom::Flow> {
        self.active.custom()
    }
}

pub async fn run(init: AppInit) -> RunOutcome {
    let _term = match Term::enter() {
        Ok(t) => t,
        Err(e) => {
            term::say_err(format_args!("mu: cannot initialise terminal: {e}\n"));
            return RunOutcome::Exit(1);
        }
    };
    term::install_panic_hook();
    let AppInit {
        host,
        schedule,
        move_source,
        cmd_tx,
        mut ev_rx,
        mut notice_rx,
        cwd,
        pick_session,
        pick_context_limit,
        view,
        theme,
        keys,
        notify,
        switches,
        hide_thinking,
        smooth_streaming,
        display,
        status_levels,
        hyperlinks,
        github,
    } = init;
    crate::text::line::set_hyperlinks(hyperlinks);
    crate::chat::blocks::set_limits(mu_front::layout::Limits::of(&display));
    let client_cfg = ClientConfig {
        theme: theme.clone(),
        keys: keys.clone(),
        notify,
        switches,
        hide_thinking,
        smooth_streaming,
        display,
        status_levels,
        hyperlinks,
        github,
    };
    let mut theme_warnings = theme::init(&theme);
    let (keys, key_warnings) = crate::keymap::Keymap::build(&keys);
    theme_warnings.extend(key_warnings);
    let (ui_tx, mut ui_rx) = unbounded_channel();
    let completions: Completions = crate::host::call(&*host, completion::COMPLETIONS, &()).await.unwrap_or_else(|e| {
        Completions { entries: Vec::new(), error: Some(format!("cannot read the completion list: {e}")) }
    });
    let startup: Startup = match crate::host::call(&*host, startup::STARTUP, &()).await {
        Ok(s) => s,
        Err(e) => {
            term::say_err(format_args!("mu: the host did not answer: {e}\n"));
            return RunOutcome::Exit(1);
        }
    };
    #[cfg(test)]
    let (services, ctx, plugins) = test_handles();
    let mut renderer = Renderer::new();
    renderer.enable_images();
    let mut app = App {
        agent: Agent::new(
            AgentView::new(!hide_thinking, smooth_streaming)
                .with_fold(match display.fold {
                    Some(mu_base::config::DisplayFold::Expanded) => mu_front::block::Fold::Expanded,
                    _ => mu_front::block::Fold::Folded,
                })
                .with_notify(switches)
                .with_retention(mu_front::agent_view::Retention::Open)
                .with_home(crate::host::host_home(host.info())),
        )
        .with_images(renderer.images_enabled()),
        host,
        #[cfg(test)]
        services,
        link: Link { cmd_tx },
        #[cfg(test)]
        ctx,
        #[cfg(test)]
        plugins,
        ui_tx,
        cwd: cwd.clone(),
        keys,
        screen: Screen {
            renderer,
            last_draw: Instant::now() - FRAME,
            dirty: true,
            child_busy: false,
            started: Instant::now(),
            status_levels,
            notify,
        },
        prompt: Prompt {
            composer: Composer::new(Some(paths::profile_home().join("history.jsonl"))).with_cwd(&cwd),
            commands: completions.entries,
            ghost_seq: 0,
            ghost_asked: String::new(),
            dirs_asked: None,
            dirs_seq: 0,
            agents_asked: None,
            agents_busy: false,
            held_back: Vec::new(),
            predict: startup.predict,
        },
        dialogs: Dialogs::default(),
        schedule: schedule.clone(),
        flows: Flows {
            model_request_seq: 0,
            pick_deliver: false,
            active: FlowSlot::Idle,
            dependencies: None,
            dependency_seq: 0,
            login_seq: 0,
            web_waiter: None,
            web_seq: 0,
            key_flow_seq: 0,
            chatgpt_seq: 0,
            gateway_seq: 0,
            mcp_login_seq: 0,
            mcp_seq: 0,
            custom_wizard_seq: 0,
        },
        onboarding: onboarding::Onboarding::default(),
        quitting: false,
        move_home: paths::Home::from_env(),
        move_checking: false,
        move_source,
        move_exit: None,
        seen_session: None,
        membership: None,
        acting: None,
        cold: None,
        cold_reads: 0,
        startup_pick: false,
        pick_context_limit,
        ctrl_c_armed: false,
        opened: Default::default(),
        forwards: Default::default(),
        github: github::Github::new(github),
        github_resub: false,
        client_cfg,
    };
    let (cols, rows) = app.screen.renderer.size();
    app.agent.set_size(cols, rows);
    for w in theme_warnings.iter().chain(startup.warnings.iter()) {
        app.agent.tr.pending.push(styled(w.clone(), |_| theme::get().fg(Role::Warn)));
    }
    if let Some(e) = completions.error {
        app.error(&e);
    }
    let offers: Vec<ImportOffer> = startup.import_offer.into_iter().chain(startup.pi_import_offer).collect();
    if !offers.is_empty() {
        if pick_session {
            let names = offers.iter().map(|o| o.source.as_str()).collect::<Vec<_>>().join(" and ");
            app.notice(&format!("{names}'s setup was not copied: /modelset import"));
        } else {
            app.open_import_offer(&offers);
        }
    }
    if !startup.untrusted_mcp.is_empty() {
        if app.dialogs.shown.is_none() && !pick_session {
            app.open_mcp_trust(startup.untrusted_mcp);
        } else {
            app.notice("this project's MCP servers are off until you trust them: /mcp trust");
        }
    }
    if !startup.refused_imports.is_empty() {
        if app.dialogs.shown.is_none() && !pick_session {
            app.open_context_trust(&startup.refused_imports);
        } else {
            app.notice("an @-import of a context file was refused: /context trust allows its directory");
        }
    }
    if pick_session {
        app.open_session_picker();
        app.startup_pick = true;
    }
    if let Some(path) = view {
        app.open_cold(path);
    } else {
        app.onboarding_start();
    }
    let mut reader = match input::Reader::new() {
        Ok(r) => r,
        Err(e) => {
            term::say_err(format_args!("mu: cannot read the terminal: {e}\n"));
            return RunOutcome::Exit(1);
        }
    };
    let mut pushed = app.host.pushed();
    let mut gh_changes = app.github.subscribe();
    let mut config_watch = mu_base::config::watch::ConfigWatcher::start(&app.move_home).ok();
    let mut tick = tokio::time::interval(Duration::from_millis(80));
    // The countdown above the composer while a prompt waits for its time.
    let mut clock = tokio::time::interval(Duration::from_secs(1));
    let mut signals = term::Shutdown::new().ok();
    let mut draw_failed = false;
    let mut agent_exited = false;
    loop {
        if let Some(p) = term::take_panic() {
            app.error(&p);
        }
        if app.screen.wants_draw() && Instant::now() >= app.screen.last_draw + FRAME {
            match app.draw() {
                Ok(()) => {}
                // The terminal hung up: nothing can be drawn on it again. Ask the agent to stop and
                // leave without a word.
                Err(e) if term::hangup(&e) => {
                    term::mark_lost();
                    app.quit();
                    break;
                }
                Err(e) if !draw_failed => {
                    // Said once: stderr is the terminal, and repeating it would flood the screen.
                    draw_failed = true;
                    term::say_err(format_args!("mu: draw failed: {e}\n"));
                }
                Err(_) => {}
            }
        }
        let due = app.screen.last_draw + FRAME;
        let cache_expiry = app.cache_expires_in();
        tokio::select! {
            inp = reader.next(), if !app.screen.child_busy && app.move_exit.is_none() => match inp {
                Some(Input::Term(e)) => app.on_terminal(e),
                Some(Input::PasteText(s)) => app.on_terminal(Event::Paste(s)),
                Some(Input::PasteImage(img)) => app.on_ui(UiMsg::ClipboardImage(Ok(Some(img)))),
                Some(Input::Status(s)) => app.notice(&s),
                Some(Input::Reply(seq)) => term::write_terminal_seq(&seq),
                None => break,
            },
            e = ev_rx.recv() => match e {
                Some(AgentEvent::Exit) => {
                    agent_exited = true;
                    break;
                }
                None => break,
                Some(e) => app.on_agent(e),
            },
            Some(()) = async { match signals.as_mut() { Some(s) => { s.next().await; Some(()) } None => std::future::pending().await } } => {
                // A second signal while shutting down means the agent is stuck: leave now.
                if app.quitting { break }
                app.quit();
            }
            Some(n) = notice_rx.recv() => app.notice(&n),
            Some(m) = ui_rx.recv() => app.on_ui(m),
            () = schedule.wake() => app.on_schedule_wake(Instant::now()),
            Some(p) = async { match pushed.as_mut() { Some(r) => r.recv().await, None => std::future::pending().await } } => app.on_pushed(p),
            _ = tick.tick(), if app.busy() => app.on_tick(),
            _ = clock.tick(), if app.schedule_pending() || matches!(app.dialogs.shown, Some(Overlay::Usage { .. })) => app.screen.dirty = true,
            Ok(()) = gh_changes.changed() => {
                if app.github.take_bell(&app.client_cfg.switches, app.agent.catching_up) {
                    app.ring();
                }
                app.screen.dirty = true;
            },
            Some(()) = async {
                match config_watch.as_mut() {
                    Some(w) => w.changed().await,
                    None => std::future::pending().await,
                }
            } => {
                app.reload_config(false);
            }
            // The footer turns `cache cold` when the cache's TTL passes, with nothing else to redraw it.
            () = async { match cache_expiry { Some(d) => tokio::time::sleep(d).await, None => std::future::pending().await } } => app.screen.dirty = true,
            _ = tokio::time::sleep_until(due.into()), if app.screen.wants_draw() => {}
            () = async {
                match &app.move_exit {
                    Some((_, deadline)) => tokio::time::sleep_until((*deadline).into()).await,
                    None => std::future::pending().await,
                }
            } => break,
        }
        if std::mem::take(&mut app.github_resub) {
            gh_changes = app.github.subscribe();
        }
        app.sync_key_flow();
    }
    // Lines committed in the last moments (a final reply, the exit notice) are drawn before the
    // terminal is handed back. A terminal that hung up takes neither the last frame nor the
    // farewell: writes to it fail, and this is exactly the path that used to abort on the panic
    // from a failed `eprint!`.
    if !term::is_lost() {
        if let Err(e) = app.draw()
            && term::hangup(&e)
        {
            term::mark_lost();
        }
        let _ = app.screen.renderer.finish();
        if app.move_exit.is_none()
            && !term::is_lost()
            && let Some(path) = app.agent.status.session_path.as_deref()
            && let Ok(host::sessions::Exists { exists: true, profile_flag: profile }) =
                host::call(app.host.as_ref(), host::sessions::SESSION_EXISTS, &path).await
        {
            let id = std::path::Path::new(path)
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.rsplit_once('_'))
                .map_or(path, |(_, id)| id);
            term::say_err(format_args!("\r\n\x1b[2mResume this session with\r\nmu {profile}--resume {id}\x1b[0m\r\n"));
        }
    }
    match app.move_exit {
        Some((request, _)) if agent_exited && !term::is_lost() => RunOutcome::Move(request),
        Some((request, _)) => {
            if !term::is_lost() {
                let hint = request.resume_hint(app.host.info().profile.as_deref());
                term::say_err(format_args!(
                    "\r\nMove not started: source shutdown was not confirmed. Resume with {hint}\r\n"
                ));
            }
            RunOutcome::Exit(1)
        }
        None => RunOutcome::Exit(0),
    }
}

impl App {
    /// Whether the screen needs redrawing on a timer: something is running, or the jobs panel is open
    /// (it follows sessions and clocks that change without any event).
    fn busy(&self) -> bool {
        self.agent.busy() || matches!(self.dialogs.shown, Some(Overlay::Jobs { .. }))
    }

    fn width(&self) -> usize {
        self.screen.renderer.size().0
    }

    fn commit(&mut self, lines: Vec<Line>) {
        self.agent.tr.commit(lines);
        self.screen.dirty = true;
    }

    fn notice(&mut self, s: &str) {
        self.local(Block::Notice { text: s.to_string(), tone: NoticeTone::Info });
    }

    fn error(&mut self, s: &str) {
        self.local(Block::Error { text: s.to_string() });
    }

    fn local(&mut self, b: Block) {
        let w = self.screen.renderer.size().0;
        self.agent.local(b, w);
        self.screen.dirty = true;
    }

    fn send(&mut self, c: Command) {
        if self.move_exit.is_some() {
            return;
        }
        #[cfg(test)]
        // A claim carries a reply handle and is in-process only.
        let c = if mu_base::wire::loopback_on() && !matches!(c, Command::Claim(_)) {
            mu_base::wire::roundtrip_command(c)
        } else {
            c
        };
        let _ = self.link.cmd_tx.send(c);
    }

    fn spin(&self) -> char {
        SPINNER[(self.screen.started.elapsed().as_millis() / 80) as usize % SPINNER.len()]
    }

    /// Rings the terminal (BEL, plus a toast where supported) when the setting is on.
    fn ring(&self) {
        if self.screen.notify {
            let name =
                self.agent.status.title.clone().unwrap_or_else(|| {
                    self.cwd.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
                });
            term::notify(&format!("mu: {name}"));
        }
    }

    fn quit(&mut self) {
        if self.quitting {
            return;
        }
        self.quitting = true;
        match self.schedule.clear() {
            0 => {}
            n => self.notice(&format!("{n} scheduled prompt(s) dropped")),
        }
        self.send(Command::Cancel);
        // What this client forwarded is its own to take back.
        transfer::unforward_now(self.forwards.take_all());
        self.notice("exiting…");
        self.send(Command::Exit);
    }

    /// Queued inputs waiting for the agent, one row each; the newest gets a hint to edit it.
    fn queue_bar(&self, w: usize) -> Vec<Line> {
        let ib = &self.agent.queued;
        let mut out: Vec<Line> = ib
            .steer
            .iter()
            .map(|s| ("steer", s))
            .chain(ib.follow_up.iter().map(|s| ("after turn", s)))
            .map(|(k, s)| styled(trunc(&format!("↳ {k}: {}", s.text.replace('\n', " ")), w), |_| dim()))
            .collect();
        if let Some(last) = out.last_mut() {
            let used: usize = line_text(last).chars().count();
            if used + 15 <= w {
                last.push(span("  shift+↑ edit", dim()));
            }
        }
        out
    }

    fn cache_expires_in(&self) -> Option<Duration> {
        status::cache_expires_in(self.agent.status.cache.as_ref()?, mu_base::message::now_ms())
    }

    fn draw(&mut self) -> std::io::Result<()> {
        let w = self.width();
        self.agent.tick(Instant::now(), w);
        self.agent.refresh_call_args();
        self.github.sync(&self.agent.status, (!self.host.is_remote()).then_some(&self.cwd));
        let (w, rows) = self.screen.renderer.size();
        let mut vp: Vec<Line> = Vec::new();
        let (live, pty_cursor) = self.agent.live_lines(w, self.spin(), &self.keys);
        vp.extend(live);
        if self.cold.is_none() {
            vp.extend(self.agent.todo_hud(w));
        }
        vp.extend(self.queue_bar(w));
        vp.extend(self.schedule_bar(w));
        vp.extend(self.onboarding_bar(w));
        let mut env = status::StatusEnv::new(&self.cwd, self.host.info());
        env.prs = self.github.prs();
        env.expanded = self.agent.default_fold.expanded();
        env.turn_elapsed = self.agent.turn_started.map(|t| t.elapsed());
        env.jobs = status::JobCounts::of(&self.agent.jobs);
        env.subagent_cost = self.agent.subagent_cost;
        env.levels = self.screen.status_levels;
        let mut status = self.agent.status.clone();
        if let Some(candidate) = &self.agent.failover_candidate {
            status.model_name = format!("{candidate} · trying failover");
        }
        if self.cold.is_some() {
            // The agent's status is that of the session it holds, not of the one on screen.
            status = StatusSnapshot { permissions: status.permissions, git: status.git, ..Default::default() };
            env.left = COLD_STATUS;
            env.right = &[];
        }
        let status_lines = status::render(&status, &env, w);
        let pty_open = self.agent.pty.is_some();
        let (lines, cur) = match &mut self.dialogs.shown {
            _ if pty_open => (vec![styled("  keys go to the command · Esc kills it".to_string(), |_| dim())], (0, 0)),
            Some(ov) => ov.render(w, rows, vp.len() + status_lines.len(), &self.keys),
            None if self.agent.observing => {
                crate::chat::composer::render_hinted(&self.prompt.composer, w, OBSERVING_HINT)
            }
            None if self.cold.is_some() => crate::chat::composer::render_hinted(&self.prompt.composer, w, cold::HINT),
            None => crate::chat::composer::render(&self.prompt.composer, w),
        };
        let cursor = pty_cursor.filter(|_| pty_open).unwrap_or((vp.len() + cur.0, cur.1));
        vp.extend(lines);
        if self.ctrl_c_armed {
            vp.push(vec![span(CTRL_C_HINT.to_string(), theme::get().fg(Role::Faint))]);
        }
        vp.extend(status_lines);
        let committed = std::mem::take(&mut self.agent.tr.pending);
        if let Err(e) = self.screen.renderer.draw(&committed, &self.agent.tr.images, &vp, cursor) {
            // Nothing reached the terminal: keep the lines for the next try, and wait a frame
            // before it so a persistent failure cannot spin the loop.
            self.agent.tr.pending = committed;
            self.screen.last_draw = Instant::now();
            return Err(e);
        }
        self.agent.tr.images.clear();
        self.screen.last_draw = Instant::now();
        self.screen.dirty = self.agent.revealing();
        Ok(())
    }

    /// Reloads the TUI's client config (`config.toml`) from disk, applying only changed sections
    /// so in-session overrides (such as `/theme`) are preserved when unrelated keys change.
    pub(super) fn reload_config(&mut self, report: bool) {
        let cfg = match mu_base::config::Configs::try_reload_in(&self.move_home) {
            Ok(c) => c,
            Err(errs) => {
                for e in errs {
                    if report {
                        self.error(&format!("config reload failed: {e}"));
                    } else {
                        self.notice(&format!("config reload failed: {e}"));
                    }
                }
                return;
            }
        };
        let mut dirty = false;

        if cfg.mu.theme != self.client_cfg.theme {
            for w in theme::init(&cfg.mu.theme) {
                self.notice(&format!("warning: {w}"));
            }
            self.client_cfg.theme = cfg.mu.theme.clone();
            dirty = true;
        }
        if cfg.mu.keys != self.client_cfg.keys {
            let (km, key_warnings) = crate::keymap::Keymap::build(&cfg.mu.keys);
            for w in key_warnings {
                self.notice(&format!("warning: {w}"));
            }
            self.keys = km;
            self.client_cfg.keys = cfg.mu.keys.clone();
            dirty = true;
        }
        if cfg.omp.completion.notify != self.client_cfg.notify {
            self.screen.notify = cfg.omp.completion.notify;
            self.client_cfg.notify = cfg.omp.completion.notify;
        }
        if cfg.mu.notify != self.client_cfg.switches {
            self.agent.set_notify(cfg.mu.notify);
            self.client_cfg.switches = cfg.mu.notify;
        }
        let hide_thinking = cfg.hide_thinking_block();
        if hide_thinking != self.client_cfg.hide_thinking {
            self.agent.set_thinking_default(!hide_thinking);
            self.client_cfg.hide_thinking = hide_thinking;
            dirty = true;
        }
        let smooth = cfg.smooth_streaming();
        if smooth != self.client_cfg.smooth_streaming {
            self.agent.set_smooth_streaming(smooth);
            self.client_cfg.smooth_streaming = smooth;
        }
        if cfg.mu.display != self.client_cfg.display {
            crate::chat::blocks::set_limits(mu_front::layout::Limits::of(&cfg.mu.display));
            if cfg.mu.display.fold != self.client_cfg.display.fold {
                let fold = match cfg.mu.display.fold {
                    Some(mu_base::config::DisplayFold::Expanded) => mu_front::block::Fold::Expanded,
                    _ => mu_front::block::Fold::Folded,
                };
                self.agent.set_default_fold(fold);
            }
            self.client_cfg.display = cfg.mu.display;
            dirty = true;
        }
        if cfg.mu.display.hyperlinks != self.client_cfg.hyperlinks {
            crate::text::line::set_hyperlinks(cfg.mu.display.hyperlinks);
            self.client_cfg.hyperlinks = cfg.mu.display.hyperlinks;
            dirty = true;
        }
        if cfg.mu.status != self.client_cfg.status_levels {
            self.screen.status_levels = cfg.mu.status;
            self.client_cfg.status_levels = cfg.mu.status;
            dirty = true;
        }
        if cfg.mu.github.enabled != self.client_cfg.github {
            self.github = github::Github::new(cfg.mu.github.enabled);
            self.client_cfg.github = cfg.mu.github.enabled;
            self.github_resub = true;
            dirty = true;
        }
        if dirty {
            self.screen.dirty = true;
        }
    }
}
