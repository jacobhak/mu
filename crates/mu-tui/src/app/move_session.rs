//! The runner starts the transfer only after the TUI and source agent exit.

use super::*;
use crate::widgets::select::{Item, Select};
use mu_common::text::sh_quote;
use mu_front::migration::{check_destination, validate};
use std::path::Path;

#[derive(Debug, PartialEq, Eq)]
pub struct MoveRequest {
    pub source: String,
    pub id: String,
    pub destination: String,
}

impl MoveRequest {
    pub fn resume_hint(&self, profile: Option<&str>) -> String {
        if self.source == "local" {
            let flag =
                profile.filter(|p| !p.is_empty()).map_or(String::new(), |p| format!(" --profile {}", sh_quote(p)));
            format!("mu{flag} --resume {}", sh_quote(&self.id))
        } else {
            format!("mu remote open {} --resume {}", sh_quote(&self.source), sh_quote(&self.id))
        }
    }
}

impl App {
    fn move_ready(&self) -> Result<(), &'static str> {
        if self.quitting || self.screen.child_busy || self.agent.catching_up || self.agent.observing {
            return Err("the session must be connected and under your control to move it");
        }
        if self.agent.busy()
            || self.agent.pty.is_some()
            || !self.agent.queued.steer.is_empty()
            || !self.agent.queued.follow_up.is_empty()
        {
            return Err("the session must be idle, with no running jobs or queued prompts, to move it");
        }
        if self.schedule_pending() {
            return Err("cancel scheduled prompts with /schedule cancel all before moving this session");
        }
        Ok(())
    }

    pub(super) fn move_cmd(&mut self, destination: &str) {
        if self.move_checking {
            return self.error("already checking a move destination");
        }
        if destination.is_empty() || destination.contains(char::is_whitespace) {
            return self.error("usage: /move NAME (a configured trusted remote or local)");
        }
        if let Err(e) = self.move_ready() {
            return self.error(e);
        }
        let Some(source) = self.move_source.clone() else {
            return self.error(
                "/move requires a local session or a named remote; arbitrary attach commands are not supported",
            );
        };
        let Some(path) = self.agent.status.session_path.clone() else {
            return self.error("no saved session to move yet");
        };
        let id = mu_base::live::id_of(Path::new(&path));
        if let Err(e) = validate(&source, &id, destination) {
            return self.error(&e.to_string());
        }
        let title = format!("Move this session from {source} to {destination}?");
        let items = vec![
            Item { label: "Cancel".into(), detail: "keep working here".into() },
            Item {
                label: "Move and attach".into(),
                detail: "stop this session and continue on the destination".into(),
            },
        ];
        let sel = Select::new(&title, items).unfiltered().context(
            "This transfers session history and the Git workspace, including uncommitted changes and untracked files. \
             The source session will be archived after the destination starts.",
        );
        let request = MoveRequest { source, id, destination: destination.into() };
        self.open_overlay(Overlay::MoveSession { sel, request, path, cwd: self.cwd.clone() });
    }

    pub(super) fn confirm_move(&mut self, request: MoveRequest, path: &str, cwd: &Path) {
        if self.move_checking {
            return self.error("already checking a move destination");
        }
        if let Err(e) = self.move_unchanged(path, cwd) {
            return self.error(e);
        }
        if request.destination == "local" {
            return self.exit_for_move(request);
        }
        self.move_checking = true;
        self.notice(&format!("checking move destination {}…", request.destination));
        let tx = self.ui_tx.clone();
        // Use the client's configuration, even when the session itself is attached remotely.
        let home = self.move_home.clone();
        let (path, cwd) = (path.to_owned(), cwd.to_owned());
        tokio::task::spawn_local(async move {
            let checked = check_destination(&home, &request.destination).await;
            let _ = tx.send(UiMsg::Host(Box::new(move |app| {
                app.move_checking = false;
                if let Err(e) = checked {
                    return app.error(&e.to_string());
                }
                if let Err(e) = app.move_unchanged(&path, &cwd) {
                    return app.error(e);
                }
                app.exit_for_move(request);
            })));
        });
    }

    fn move_unchanged(&self, path: &str, cwd: &Path) -> Result<(), &'static str> {
        self.move_ready()?;
        if self.agent.status.session_path.as_deref() != Some(path) || self.cwd.as_path() != cwd {
            return Err("the session or its working directory changed; run /move again");
        }
        Ok(())
    }

    fn exit_for_move(&mut self, request: MoveRequest) {
        // Unlike ordinary quit, do not send Cancel: moving is not permission to abort a turn.
        if self.link.cmd_tx.send(Command::Exit).is_err() {
            let hint = request.resume_hint(self.host.info().profile.as_deref());
            return self.error(&format!("could not stop the source session; resume with {hint}"));
        }
        self.quitting = true;
        transfer::unforward_now(self.forwards.take_all());
        self.notice(&format!("closing the source session to move to {}…", request.destination));
        self.move_exit = Some((request, Instant::now() + Duration::from_secs(5)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::keys::tests::{in_local, press, test_app_with_commands, transcript_text};
    use crossterm::event::{KeyCode, KeyModifiers};

    const ID: &str = "01943e23-a000-7000-8000-000000000001";

    fn session() -> (App, UnboundedReceiver<Command>) {
        let (mut app, commands) = test_app_with_commands(std::env::temp_dir().join("mu-move-test-history.jsonl"));
        app.agent.status.session_path = Some(format!("/sessions/2026-01-01_{ID}.jsonl"));
        (app, commands)
    }

    fn configured_destinations(app: &mut App) -> (mu_testutil::TempDir, UnboundedReceiver<UiMsg>) {
        let dir = mu_testutil::tmp();
        app.move_home = paths::Home::at(dir.path());
        std::fs::create_dir_all(app.move_home.profile_home()).unwrap();
        std::fs::write(
            app.move_home.config_path(),
            r#"[sessions]
sources = [["printf", '%s\n',
    '{"remote":"buildbox","host":["unused-host"],"new":["unused-start"]}',
    '{"remote":"start-only","new":["unused-start"]}',
    '{"remote":"host-only","host":["unused-host"]}',
]]
"#,
        )
        .unwrap();
        let (ui_tx, ui_rx) = unbounded_channel();
        app.ui_tx = ui_tx;
        (dir, ui_rx)
    }

    async fn finish_lookup(app: &mut App, ui_rx: &mut UnboundedReceiver<UiMsg>) {
        app.on_ui(tokio::time::timeout(Duration::from_secs(5), ui_rx.recv()).await.unwrap().unwrap());
    }

    fn key(app: &mut App, code: KeyCode) {
        app.on_terminal(press(code, KeyModifiers::NONE));
    }

    fn accept(app: &mut App) {
        key(app, KeyCode::Down);
        key(app, KeyCode::Enter);
    }

    #[test]
    fn cancel_is_the_default_and_escape_also_keeps_the_session_open() {
        let (mut app, mut commands) = session();
        for cancel in [KeyCode::Enter, KeyCode::Esc] {
            app.move_cmd("buildbox");
            assert!(matches!(app.dialogs.shown, Some(Overlay::MoveSession { .. })));
            assert!(commands.try_recv().is_err());
            key(&mut app, cancel);
            assert!(app.dialogs.shown.is_none());
            assert!(!app.quitting);
            assert!(commands.try_recv().is_err());
        }
    }

    #[test]
    fn confirmed_moves_only_send_exit_and_keep_the_actual_source_for_attach() {
        in_local(async {
            for (source, destination) in [("local", "buildbox"), ("other-remote", "buildbox"), ("buildbox", "local")] {
                let (mut app, mut commands) = session();
                let (_dir, mut ui_rx) = configured_destinations(&mut app);
                app.move_source = Some(source.into());
                app.submit(format!("/move {destination}").into(), false);
                assert!(matches!(app.dialogs.shown, Some(Overlay::MoveSession { .. })));
                accept(&mut app);
                if destination != "local" {
                    assert!(!app.quitting);
                    assert!(commands.try_recv().is_err(), "no Exit before the lookup returns");
                    finish_lookup(&mut app, &mut ui_rx).await;
                }
                assert!(matches!(commands.try_recv(), Ok(Command::Exit)));
                assert!(commands.try_recv().is_err(), "move does not send Cancel");
                let (request, _) = app.move_exit.unwrap();
                assert_eq!(
                    (request.id.as_str(), request.source.as_str(), request.destination.as_str()),
                    (ID, source, destination)
                );
            }
        });
    }

    #[test]
    fn missing_or_incomplete_named_destination_keeps_the_source_open() {
        in_local(async {
            for source in ["local", "other-remote"] {
                let (mut app, mut commands) = session();
                let (_dir, mut ui_rx) = configured_destinations(&mut app);
                app.move_source = Some(source.into());
                for (destination, reason) in [
                    ("typo", "no trusted host command"),
                    ("start-only", "no trusted host command"),
                    ("host-only", "the remote does not advertise an agent start command"),
                ] {
                    app.submit(format!("/move {destination}").into(), false);
                    accept(&mut app);
                    finish_lookup(&mut app, &mut ui_rx).await;
                    assert!(transcript_text(&app).contains(&format!("{destination}: {reason}")));
                    assert!(!app.quitting);
                    assert!(app.move_exit.is_none());
                    assert!(commands.try_recv().is_err());
                }
            }
        });
    }

    #[test]
    fn a_successful_lookup_does_not_close_a_session_that_became_busy() {
        in_local(async {
            let (mut app, mut commands) = session();
            let (_dir, mut ui_rx) = configured_destinations(&mut app);
            app.move_cmd("buildbox");
            accept(&mut app);
            app.agent.running = true;
            finish_lookup(&mut app, &mut ui_rx).await;
            assert!(transcript_text(&app).contains("must be idle"));
            assert!(!app.quitting);
            assert!(app.move_exit.is_none());
            assert!(commands.try_recv().is_err());
        });
    }

    #[test]
    fn move_rechecks_idle_and_session_identity_after_confirmation_opens() {
        let (mut app, mut commands) = session();
        app.move_cmd("buildbox");
        app.agent.running = true;
        accept(&mut app);
        assert!(transcript_text(&app).contains("must be idle"));

        app.agent.running = false;
        app.move_cmd("buildbox");
        app.cwd = "/somewhere-else".into();
        accept(&mut app);
        assert!(transcript_text(&app).contains("working directory changed"));
        assert!(app.move_exit.is_none());
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn arbitrary_attach_and_same_host_are_refused_without_closing() {
        let (mut app, mut commands) = session();
        app.move_source = None;
        app.move_cmd("buildbox");
        assert!(transcript_text(&app).contains("arbitrary attach commands"));
        assert!(app.dialogs.shown.is_none());

        app.move_source = Some("local".into());
        app.move_cmd("local");
        assert!(app.dialogs.shown.is_none());
        assert!(app.move_exit.is_none());
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn a_closed_agent_channel_does_not_start_a_move() {
        let (mut app, commands) = session();
        app.move_source = Some("buildbox".into());
        app.move_cmd("local");
        drop(commands);
        accept(&mut app);
        assert!(app.move_exit.is_none());
        assert!(!app.quitting);
        assert!(transcript_text(&app).contains(&format!("resume with mu remote open 'buildbox' --resume '{ID}'")));
    }

    #[test]
    fn recovery_points_to_the_source_not_the_destination() {
        let request = MoveRequest { source: "local".into(), id: ID.into(), destination: "buildbox".into() };
        assert_eq!(request.resume_hint(Some("work")), format!("mu --profile 'work' --resume '{ID}'"));
        let request = MoveRequest { source: "buildbox".into(), destination: "local".into(), ..request };
        assert_eq!(request.resume_hint(None), format!("mu remote open 'buildbox' --resume '{ID}'"));
    }
}
