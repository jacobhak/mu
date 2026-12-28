//! A dormant conversation on screen for reading (`history_page`): nothing is locked or started, and
//! the agent keeps the session it had, until a message is sent. That message claims the session.

use super::*;
use crate::keymap::KeymapExt as _;
use crossterm::event::{KeyCode, KeyModifiers};
use mu_base::events::{ClaimCall, SubagentState};
use mu_front::host::history::{HISTORY_PAGE, Page, PageArgs};
use mu_front::limits::PAGE_BYTES;
use mu_session::session::list::{self, id_of};
use serde::Deserialize as _;
use serde_json::Value;
use std::path::Path;
use tokio::sync::oneshot;

/// The composer's placeholder over a conversation that is only being read.
pub(super) const HINT: &str = "type here to continue · reading";
/// Said under a conversation as it is opened for reading.
pub(super) const NOTICE: &str = "reading · send a message to continue";
const EARLIER_NOTICE: &str = "earlier messages are not shown · PageUp loads them";
pub(super) const NEEDS_OPEN: &str = "this session is only being read: send a message to continue it first";

/// Built-ins that do not act on the agent's session.
pub(super) fn runs_cold(name: &str) -> bool {
    matches!(
        name,
        "exit"
            | "quit"
            | "detach"
            | "reconnect"
            | "new"
            | "resume"
            | "archive"
            | "unarchive"
            | "session"
            | "hotkeys"
            | "theme"
            | "copy"
            | "reply"
            | "open"
            | "image"
            | "login"
            | "logout"
            | "web"
            | "dependencies"
            | "roles"
            | "modelset"
            | "usage"
            | "memory"
            | "skills"
            | "plugins"
            | "mcp"
            | "context"
            | "reload"
            | "agents"
            | "remote"
            | "jobs"
    )
}

pub(super) struct Cold {
    pub(super) path: PathBuf,
    read: u64,
    state: State,
    /// The pages on screen as the host sent them, newest first: events do not clone, and an older page is drawn
    /// above by drawing them all again.
    pages: Vec<Value>,
    /// Where the history before the pages ends.
    earlier: Option<String>,
    paging: bool,
    /// Typing that waits for the claim's answer.
    held: Vec<Event>,
}

enum State {
    Loading,
    Reading,
    Claiming,
}

impl Cold {
    pub(super) fn claiming(&self) -> bool {
        matches!(self.state, State::Claiming)
    }
}

impl App {
    /// Whether `path`, which no process holds, is shown before it is taken. A remote agent, and
    /// commands going over a wire, can only resume.
    pub(super) fn reads_cold(&self, path: &Path) -> bool {
        !self.host.is_remote()
            && (cfg!(test) || !mu_base::wire::loopback_on())
            && self.agent.status.session_path.as_deref().map(Path::new) != Some(path)
    }

    /// Shows the stored conversation at `path`; the agent is not told.
    pub(super) fn open_cold(&mut self, path: PathBuf) {
        if self.agent.running {
            return self.notice(mu_front::commands::BUSY);
        }
        // They would report into the conversation being read.
        if self.agent.jobs.iter().any(|j| matches!(j.state, SubagentState::Queued | SubagentState::Running)) {
            return self.notice("background jobs are running here: wait for them or /jobs kill all first");
        }
        self.cold_reads += 1;
        let read = self.cold_reads;
        self.cold = Some(Cold {
            path: path.clone(),
            read,
            state: State::Loading,
            pages: Vec::new(),
            earlier: None,
            paging: false,
            held: Vec::new(),
        });
        self.read_cold(read, path, None);
    }

    /// Reads one page: the newest without `upto`, else the one before it.
    fn read_cold(&mut self, read: u64, path: PathBuf, upto: Option<String>) {
        let args = PageArgs { session: path, upto, budget: PAGE_BYTES, usage: true, compact: false, tool: None };
        self.host_call(HISTORY_PAGE, &args, move |app, r: Result<Value, String>| {
            let Some(cold) = app.cold.as_mut().filter(|c| c.read == read) else { return };
            let older = std::mem::take(&mut cold.paging);
            // A claim owns the screen by now: the older page is dropped, to be asked for again.
            if older && !matches!(cold.state, State::Reading) {
                return;
            }
            let page = r.and_then(|v| Page::deserialize(&v).map(|p| (p.earlier, v)).map_err(|e| e.to_string()));
            match page {
                Ok((earlier, page)) => {
                    cold.earlier = earlier;
                    cold.pages.push(page);
                    if older {
                        app.redraw_cold();
                    } else {
                        app.show_cold();
                    }
                }
                Err(e) if older => app.error(&format!("cannot read earlier messages: {e}")),
                Err(e) => {
                    app.cold = None;
                    app.error(&format!("cannot read the session: {e}"));
                }
            }
        });
    }

    fn show_cold(&mut self) {
        let Some(cold) = &mut self.cold else { return };
        cold.state = State::Reading;
        self.agent.todo.clear();
        self.draw_cold();
        self.note_read_session();
    }

    fn draw_cold(&mut self) {
        let Some(cold) = &self.cold else { return };
        let id = id_of(&cold.path);
        let earlier = cold.earlier.is_some();
        let events: Vec<AgentEvent> =
            cold.pages.iter().rev().filter_map(|p| Page::deserialize(p).ok()).flat_map(|p| p.events).collect();
        self.commit(vec![styled(format!("── reading session {id}"), |_| dim())]);
        if earlier {
            self.notice(EARLIER_NOTICE);
        }
        for e in events {
            self.on_agent(e);
        }
        self.notice(NOTICE);
    }

    /// The terminal's scrollback cannot be added to at the top, so it is cleared and drawn again. The status and
    /// jobs are the held session's and stay.
    fn redraw_cold(&mut self) {
        let status = std::mem::take(&mut self.agent.status);
        let jobs = std::mem::take(&mut self.agent.jobs);
        self.on_agent(AgentEvent::Replay(true));
        self.draw_cold();
        self.on_agent(AgentEvent::Replay(false));
        self.agent.status = status;
        self.agent.jobs = jobs;
    }

    /// Asks for the page before those on screen; false when there is none to ask for.
    pub(super) fn load_earlier(&mut self) -> bool {
        let Some(cold) = &mut self.cold else { return false };
        if !matches!(cold.state, State::Reading) || cold.paging || cold.earlier.is_none() {
            return false;
        }
        cold.paging = true;
        let (read, path, upto) = (cold.read, cold.path.clone(), cold.earlier.clone());
        self.read_cold(read, path, upto);
        true
    }

    /// Holds typing while a claim is out, so that it lands after a draft that comes back and in the
    /// session that was taken. Keys that stop or leave go through.
    pub(super) fn held_for_claim(&mut self, e: &Event) -> bool {
        let typing = match e {
            Event::Paste(_) => true,
            Event::Key(k) => k.code != KeyCode::Esc && !k.modifiers.contains(KeyModifiers::CONTROL),
            _ => false,
        };
        match &mut self.cold {
            Some(c) if typing && c.claiming() && self.dialogs.shown.is_none() => {
                c.held.push(e.clone());
                true
            }
            _ => false,
        }
    }

    /// `/resume` of a session that is not read first.
    pub(super) fn resume(&mut self, path: PathBuf) {
        let cold = self.cold.is_some();
        if cold {
            if self.agent.running {
                return self.notice(mu_front::commands::BUSY);
            }
            // A refusal by the agent would leave its session under a transcript that is not its own.
            if self.agent.status.session_path.as_deref().map(Path::new) != Some(path.as_path()) {
                return self.notice("that session is open in another mu: not resumed");
            }
        }
        self.cold = None;
        self.send(Command::Resume(path));
        if let Some(max) = self.pick_context_limit.take() {
            self.send(Command::SetContextLimit(max));
        }
        if cold {
            self.deliver_scheduled();
        }
    }

    /// The first message to the conversation being read: the agent takes the session and sends it,
    /// or nothing is sent and it comes back to the composer.
    pub(super) fn claim(&mut self, input: UserInput) {
        let running = self.agent.running;
        let Some(cold) = &mut self.cold else { return };
        let refusal = match cold.state {
            State::Loading => Some("the conversation is still loading: not sent"),
            State::Claiming => Some("still opening this session: not sent"),
            State::Reading if running => Some("the previous session is busy: not sent"),
            State::Reading => None,
        };
        if let Some(why) = refusal {
            self.restore_unsent(input);
            return self.notice(why);
        }
        // The session works where it last did; it is not run somewhere else instead.
        let gone = list::last_cwd(&cold.path).or_else(|| list::header_cwd(&cold.path)).filter(|d| !d.is_dir());
        if let Some(dir) = gone {
            self.restore_unsent(input);
            return self.notice(&format!("{} no longer exists: not sent", dir.display()));
        }
        cold.state = State::Claiming;
        let (read, path) = (cold.read, cold.path.clone());
        let (reply, answer) = oneshot::channel();
        self.agent.running = true;
        self.send(Command::Claim(Box::new(ClaimCall { path, input: input.clone(), reply })));
        let tx = self.ui_tx.clone();
        tokio::task::spawn_local(async move {
            let claimed = answer.await.unwrap_or(false);
            let _ = tx.send(UiMsg::Host(Box::new(move |app| app.claimed(read, claimed, input))));
        });
    }

    fn claimed(&mut self, read: u64, claimed: bool, input: UserInput) {
        let current = self.cold.as_mut().filter(|c| c.read == read);
        let is_current = current.is_some();
        let mut held = Vec::new();
        if let Some(cold) = current {
            held = std::mem::take(&mut cold.held);
            cold.state = State::Reading;
        }
        if claimed {
            if is_current {
                self.cold = None;
                self.deliver_scheduled();
            }
        } else {
            if is_current {
                self.agent.running = false;
            }
            self.restore_unsent(input);
            self.error("message not sent: it is back in the composer");
            // Typing goes back in; an Enter would send the draft again unasked.
            held.retain(|e| !matches!(e, Event::Key(k) if self.keys.hit_event(&crate::keymap::SUBMIT, k)));
        }
        for e in held {
            self.on_terminal(e);
        }
    }

    fn restore_unsent(&mut self, input: UserInput) {
        // A skill or command goes back as typed.
        let input = match input.command.clone() {
            Some(typed) => UserInput::from(typed),
            None => input,
        };
        self.restore_queued(vec![input]);
    }
}

#[cfg(test)]
mod tests {
    use super::super::keys::tests::{Sink, in_local, test_app_with_commands, transcript_text};
    use super::*;
    use crate::host::{Answer, HostInfo, Pushed};
    use crossterm::event::KeyEvent;
    use mu_base::lifecycle::{
        ActionReply, ListPage, Observation, Quiet, Revision, RowState, SESSION_ACTION, SESSION_LIST, SessionRow,
    };
    use serde_json::{Value, json};
    use std::cell::RefCell;
    use std::rc::Rc;
    use tokio::sync::mpsc::UnboundedReceiver;

    const HELD: &str = "/s/2026-01-01_held.jsonl";
    const READ: &str = "/s/2026-01-01_abc.jsonl";
    const PAGED: &str = "/s/2026-01-01_long.jsonl";

    type Calls = Rc<RefCell<Vec<(String, Value)>>>;

    struct Fake {
        info: HostInfo,
        calls: Calls,
    }

    impl Host for Fake {
        fn info(&self) -> &HostInfo {
            &self.info
        }

        fn call(&self, name: &str, args: Value) -> Answer {
            self.calls.borrow_mut().push((name.to_string(), args.clone()));
            let state = RowState::Idle { revision: Revision(3), holder: Quiet::Dormant, offer: None };
            let row = SessionRow {
                id: "abc".into(),
                path: READ.into(),
                title: "Retry dropped streams".into(),
                cwd: "/w".into(),
                modified: 0,
                group: state.group(),
                observation: Observation::Current { row: state },
            };
            let notice = |s: &str| serde_json::to_value(AgentEvent::Notice(s.into())).unwrap();
            Answer::Ready(match name {
                HISTORY_PAGE if args["session"] == PAGED && args["upto"].is_null() => {
                    Ok(json!({"events": [notice("newest words")], "earlier": "e1"}))
                }
                HISTORY_PAGE if args["session"] == PAGED => {
                    Ok(json!({"events": [notice("oldest words")], "earlier": null}))
                }
                HISTORY_PAGE => Ok(json!({
                    "events": [serde_json::to_value(AgentEvent::Notice("stored words".into())).unwrap()],
                    "earlier": null,
                })),
                SESSION_LIST => Ok(serde_json::to_value(ListPage { rows: vec![row], next_cursor: None }).unwrap()),
                SESSION_ACTION => Ok(serde_json::to_value(ActionReply::Done { row }).unwrap()),
                _ => Err(format!("the host has no call {name}")),
            })
        }

        fn pushed(&self) -> Option<UnboundedReceiver<Pushed>> {
            None
        }
    }

    fn reading() -> (App, Calls, UnboundedReceiver<Command>, UnboundedReceiver<UiMsg>) {
        let history = std::env::temp_dir().join(format!("mu-cold-{}", uuid::Uuid::new_v4())).join("h.jsonl");
        let (mut app, commands) = test_app_with_commands(history);
        let calls = Calls::default();
        app.host = Rc::new(Fake { info: HostInfo::default(), calls: calls.clone() });
        let (ui_tx, ui_rx) = unbounded_channel();
        app.ui_tx = ui_tx;
        app.agent.status.session_path = Some(HELD.into());
        app.agent.status.model_id = "p/m".into();
        app.open_cold(READ.into());
        (app, calls, commands, ui_rx)
    }

    /// The claim the app asked for, which must be the only command.
    fn claim_sent(commands: &mut UnboundedReceiver<Command>) -> ClaimCall {
        let Ok(c) = commands.try_recv() else { panic!("no command") };
        // `send` passes a claim as it is, on the wire loopback too.
        let Command::Claim(call) = c else { panic!("not a claim") };
        assert!(commands.try_recv().is_err());
        *call
    }

    #[test]
    fn a_context_limit_is_sent_to_the_session_on_screen_only() {
        let (mut app, _calls, mut commands, _rx) = reading();
        app.slash("context limit max");
        assert!(commands.try_recv().is_err(), "the agent holds another session");
        assert!(transcript_text(&app).contains(NEEDS_OPEN));
        app.cold = None;
        app.agent.running = true;
        app.slash("context limit max");
        assert!(matches!(commands.try_recv(), Ok(Command::SetContextLimit(true))));
        app.slash("context limit reset");
        assert!(matches!(commands.try_recv(), Ok(Command::SetContextLimit(false))));
        app.slash("context limit 200000");
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn a_cold_view_shows_the_conversation_and_tells_the_agent_nothing() {
        let (app, calls, mut commands, _rx) = reading();
        assert!(transcript_text(&app).contains("stored words"));
        assert!(transcript_text(&app).contains(NOTICE));
        assert_eq!(calls.borrow()[0].1["session"], READ);
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn the_footer_of_a_cold_view_says_nothing_of_the_held_session() {
        let (mut app, _calls, _commands, _rx) = reading();
        app.agent.status.model_name = "Held Model".into();
        app.agent.status.title = Some("Held title".into());
        app.agent.status.mode = Some("heldmode".into());
        app.agent.status.cost = 12.34;
        app.agent.subagent_cost = 5.0;
        let sink = Sink::default();
        app.screen.renderer = crate::render::Renderer::fixed(sink.clone(), (120, 20));
        app.draw().unwrap();
        let out = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
        assert!(out.contains(HINT), "{out:?}");
        for held in ["Held Model", "Held title", "heldmode", "12.3", "no model"] {
            assert!(!out.contains(held), "{held}: {out:?}");
        }
    }

    #[test]
    fn a_long_session_shows_its_newest_page_and_loads_older_ones_on_request() {
        let (mut app, calls, mut commands, _rx) = reading();
        app.cold = None;
        calls.borrow_mut().clear();
        app.open_cold(PAGED.into());
        let shown = transcript_text(&app);
        assert!(shown.contains("newest words") && !shown.contains("oldest words"), "{shown}");
        assert!(shown.contains(EARLIER_NOTICE));
        assert_eq!(calls.borrow().iter().filter(|(n, _)| n == HISTORY_PAGE).count(), 1);

        app.on_terminal(Event::Key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE)));
        let shown = transcript_text(&app);
        let (old, new) = (shown.find("oldest words").unwrap(), shown.find("newest words").unwrap());
        assert!(old < new && !shown.contains(EARLIER_NOTICE), "{shown}");
        assert_eq!(calls.borrow().last().unwrap().1["upto"], "e1");
        assert_eq!(app.agent.status.session_path.as_deref(), Some(HELD));
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn a_message_to_a_session_whose_directory_is_gone_stays_a_draft() {
        let (mut app, _calls, mut commands, _rx) = reading();
        let dir = mu_testutil::tmp();
        let path = dir.path().join("2026-01-01_gone.jsonl");
        let gone = dir.path().join("removed");
        std::fs::write(&path, format!("{}\n", json!({"type":"session","version":3,"id":"gone","cwd":gone}))).unwrap();
        app.cold = None;
        app.open_cold(path);
        app.submit("go on".into(), false);
        assert_eq!(app.prompt.composer.text(), "go on");
        assert!(transcript_text(&app).contains("no longer exists"));
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn the_first_message_claims_the_session_once() {
        let (mut app, _calls, mut commands, mut rx) = reading();
        in_local(async {
            app.submit("go on".into(), false);
            app.submit("and this".into(), false);
            let call = claim_sent(&mut commands);
            assert_eq!((call.path, call.input.text.as_str()), (PathBuf::from(READ), "go on"));
            assert_eq!(app.prompt.composer.text(), "and this");
            call.reply.send(true).unwrap();
            app.on_ui(rx.recv().await.unwrap());
        });
        assert!(app.cold.is_none() && commands.try_recv().is_err());
    }

    #[test]
    fn a_refused_claim_restores_the_draft_and_keeps_reading() {
        let (mut app, _calls, mut commands, mut rx) = reading();
        in_local(async {
            app.submit("go on".into(), false);
            claim_sent(&mut commands).reply.send(false).unwrap();
            app.on_ui(rx.recv().await.unwrap());
        });
        assert_eq!(app.prompt.composer.text(), "go on");
        assert!(app.cold.is_some() && !app.agent.running);
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn typing_during_a_refused_claim_lands_after_the_draft() {
        let (mut app, _calls, mut commands, mut rx) = reading();
        in_local(async {
            app.submit("go on".into(), false);
            for code in [KeyCode::Char('q'), KeyCode::Enter] {
                app.on_terminal(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
            }
            claim_sent(&mut commands).reply.send(false).unwrap();
            app.on_ui(rx.recv().await.unwrap());
        });
        assert_eq!(app.prompt.composer.text(), "go onq");
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn archive_acts_on_the_session_being_read() {
        let (mut app, calls, mut commands, _rx) = reading();
        app.submit("/archive".into(), false);
        let sent: Vec<_> =
            calls.borrow().iter().filter(|(n, _)| n == SESSION_ACTION).map(|(_, a)| a["session"].clone()).collect();
        assert_eq!(sent, [json!("abc")]);
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn commands_for_the_agents_session_wait_for_a_claim() {
        let (mut app, _calls, mut commands, _rx) = reading();
        app.submit("/compact".into(), false);
        app.submit("!ls".into(), false);
        assert!(transcript_text(&app).contains(NEEDS_OPEN));
        assert!(commands.try_recv().is_err());
        app.submit("/new".into(), false);
        assert!(app.cold.is_none() && matches!(commands.try_recv(), Ok(Command::NewSession)));
    }
}
