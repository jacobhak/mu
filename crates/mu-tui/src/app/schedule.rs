//! `/schedule`: a prompt sent after a delay, once no turn is running.

use super::*;
use mu_base::config::parse_duration;
use mu_base::events::wait_text;
use mu_front::host::schedule::{Row, Status};

fn row(e: &Row, n: usize) -> String {
    let when = match e.status {
        Status::Scheduled => format!("in {}", e.remaining),
        Status::Waiting => "waiting for the turn to end".into(),
        Status::Paused => format!("paused · {} left", e.remaining),
    };
    format!("{n} · {when} · {}", e.prompt.replace('\n', " "))
}

impl App {
    /// Whether a prompt is waiting, so the countdown redraws.
    pub(super) fn schedule_pending(&self) -> bool {
        !self.schedule.is_empty()
    }

    /// `/schedule <delay> <prompt>`, `/schedule list`, `/schedule cancel [N|all]`.
    pub(super) fn schedule_cmd(&mut self, arg: &str) {
        let arg = arg.trim();
        let (verb, rest) = arg.split_once(char::is_whitespace).map_or((arg, ""), |(a, b)| (a, b.trim()));
        match verb {
            "" | "list" => self.list_schedule(),
            "cancel" => self.cancel_schedule(rest),
            delay => self.add_schedule(delay, rest),
        }
    }

    fn add_schedule(&mut self, delay: &str, text: &str) {
        let usage =
            "usage: /schedule <delay> <prompt> | list | cancel [N|all]; the delay is a duration such as 10m or 1h30m";
        let Some(d) = parse_duration(delay).filter(|d| *d > Duration::ZERO) else {
            return self.error(&format!("{usage}: {delay:?} is not one"));
        };
        if text.is_empty() {
            return self.error("usage: /schedule <delay> <prompt>: the prompt to send is missing");
        }
        match self.schedule.add(delay, text, Instant::now()) {
            Ok(()) => self.notice(&format!("scheduled in {}: {text}", wait_text(d))),
            Err(error) => self.error(&error),
        }
    }

    pub(super) fn on_schedule_wake(&mut self, now: Instant) {
        self.screen.dirty = true;
        let due = self.schedule.mark_due(now);
        if self.agent.running {
            for head in due {
                self.notice(&format!("scheduled prompt due; sent when the turn ends: {head}"));
            }
        } else {
            self.deliver_scheduled();
        }
    }

    /// Sends the prompts that came due while a turn ran. Nothing runs now, so they go out in order.
    pub(super) fn deliver_scheduled(&mut self) {
        // Nothing goes to the agent's session while another conversation is being read.
        if self.agent.running || self.quitting || self.cold.is_some() {
            return;
        }
        while let Some(prompt) = self.schedule.take_due() {
            self.deliver_schedule(prompt);
        }
    }

    fn deliver_schedule(&mut self, prompt: String) {
        if self.agent.status.model_id.is_empty() {
            return self.error(
                "scheduled prompt dropped: no model chosen: sign in with /login if you have not, then pick one with /model",
            );
        }
        // A follow-up only when a turn already runs: another due prompt started one just now, and
        // the text is answered at the end of that pass rather than interrupting it.
        self.send_prompt(UserInput::from(prompt), true);
    }

    fn list_schedule(&mut self) {
        let rows = self.schedule_rows();
        if rows.is_empty() {
            return self.notice("no scheduled prompts");
        }
        self.notice(&rows.join("\n"));
    }

    fn cancel_schedule(&mut self, arg: &str) {
        match arg {
            "" | "all" => match self.schedule.clear() {
                0 => self.notice("no scheduled prompts"),
                n => self.notice(&format!("cancelled {n} scheduled prompt(s)")),
            },
            n => match n.parse::<usize>().ok().and_then(|n| self.schedule.remove_at(n)) {
                Some(prompt) => self.notice(&format!("cancelled: {}", prompt.lines().next().unwrap_or_default())),
                None => self.error(&format!("usage: /schedule cancel [N|all]; {n:?} is not a pending prompt")),
            },
        }
    }

    fn schedule_rows(&self) -> Vec<String> {
        self.schedule.rows(Instant::now()).iter().enumerate().map(|(i, e)| row(e, i + 1)).collect()
    }

    /// The pending prompts and their countdown, above the composer.
    pub(super) fn schedule_bar(&self, w: usize) -> Vec<Line> {
        let mut out: Vec<Line> =
            self.schedule_rows().iter().map(|row| styled(trunc(&format!("⏱ {row}"), w), |_| dim())).collect();
        if let Some(last) = out.last_mut() {
            let used: usize = line_text(last).chars().count();
            let hint = "  /schedule cancel";
            if used + hint.len() <= w {
                last.push(span(hint, dim()));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::keys::tests::{in_local, test_app_with_commands, transcript_text};
    use super::*;
    use mu_base::events::Command;
    use tokio::sync::mpsc::UnboundedReceiver;

    /// An app with a model chosen (a delivered prompt needs one) and its command receiver.
    fn app() -> (App, UnboundedReceiver<Command>, mu_testutil::TempDir) {
        let dir = mu_testutil::tmp();
        let (mut app, cmds) = test_app_with_commands(dir.join("history.jsonl"));
        app.agent.status.model_id = "anthropic/claude".into();
        (app, cmds, dir)
    }

    fn bar(app: &App) -> String {
        app.schedule_bar(120).iter().map(line_text).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn a_schedule_is_kept_with_its_delay_and_listed() {
        in_local(async {
            let (mut app, _cmds, _dir) = app();
            app.schedule_cmd("1h30m check the build");
            // The stored delay is fixed; the rendered countdown keeps ticking between commands.
            let shown = bar(&app);
            assert!(shown.starts_with("⏱ 1 · in 1h "), "{shown}");
            assert!(shown.ends_with("m · check the build  /schedule cancel"), "{shown}");
            assert_eq!(app.schedule.rows(Instant::now())[0].delay, "1h30m");
            assert!(transcript_text(&app).contains("scheduled in 1h 30m: check the build"));
            app.schedule_cmd("list");
            let text = transcript_text(&app);
            assert!(
                text.lines().any(|line| line.contains("1 · in 1h ") && line.ends_with("m · check the build")),
                "{text}"
            );
        });
    }

    #[test]
    fn a_bad_delay_or_a_missing_prompt_is_refused() {
        in_local(async {
            let (mut app, _cmds, _dir) = app();
            app.schedule_cmd("soon check the build");
            app.schedule_cmd("10m");
            app.schedule_cmd("0s now");
            assert!(app.schedule.is_empty());
            let text = transcript_text(&app);
            assert!(text.contains("is not one"), "{text}");
            assert!(text.contains("the prompt to send is missing"), "{text}");
        });
    }

    #[test]
    fn cancel_drops_one_by_number_or_all() {
        in_local(async {
            let (mut app, _cmds, _dir) = app();
            app.schedule_cmd("10m one");
            app.schedule_cmd("20m two");
            app.schedule_cmd("cancel 2");
            let rows = app.schedule_rows();
            assert!(matches!(&rows[..], [row] if row.starts_with("1 · in ") && row.ends_with(" · one")), "{rows:?}");
            app.schedule_cmd("cancel");
            assert!(app.schedule.is_empty());
            assert!(transcript_text(&app).contains("cancelled 1 scheduled prompt(s)"));
            app.schedule_cmd("cancel 3");
            assert!(transcript_text(&app).contains("is not a pending prompt"));
        });
    }

    #[test]
    fn a_due_prompt_sends_at_once_when_nothing_runs() {
        in_local(async {
            let (mut app, mut cmds, _dir) = app();
            app.schedule_cmd("10m rehearse the deploy");
            let due = Instant::now() + Duration::from_secs(600);
            app.on_schedule_wake(due);
            assert!(app.schedule.is_empty());
            assert!(matches!(cmds.try_recv(), Ok(Command::Prompt(i)) if i.text == "rehearse the deploy"));
            assert!(app.agent.running, "the prompt starts a turn");
        });
    }

    #[test]
    fn a_due_prompt_waits_for_the_running_turn_to_end() {
        in_local(async {
            let (mut app, mut cmds, _dir) = app();
            app.schedule_cmd("10m rehearse the deploy");
            let due = Instant::now() + Duration::from_secs(600);
            app.agent.running = true;
            app.on_schedule_wake(due);
            assert!(cmds.try_recv().is_err(), "a turn is running: nothing goes out");
            assert!(bar(&app).contains("waiting for the turn to end"), "{}", bar(&app));
            assert!(transcript_text(&app).contains("sent when the turn ends"));

            app.on_agent(AgentEvent::TurnEnd { aborted: false });
            assert!(app.schedule.is_empty(), "delivered at the turn's end");
            assert!(matches!(cmds.try_recv(), Ok(Command::Prompt(i)) if i.text == "rehearse the deploy"));
        });
    }

    #[test]
    fn a_cancelled_deadline_is_ignored_when_its_timer_fires() {
        in_local(async {
            let (mut app, mut cmds, _dir) = app();
            app.schedule_cmd("10m rehearse the deploy");
            let due = Instant::now() + Duration::from_secs(600);
            app.schedule_cmd("cancel");
            app.on_schedule_wake(due);
            assert!(cmds.try_recv().is_err());
            assert!(app.schedule.is_empty());
        });
    }

    #[test]
    fn a_due_prompt_is_dropped_when_no_model_is_chosen() {
        in_local(async {
            let (mut app, mut cmds, _dir) = app();
            app.agent.status.model_id.clear();
            app.schedule_cmd("10m rehearse the deploy");
            let due = Instant::now() + Duration::from_secs(600);
            app.on_schedule_wake(due);
            assert!(cmds.try_recv().is_err());
            assert!(transcript_text(&app).contains("scheduled prompt dropped: no model chosen"));
        });
    }

    #[test]
    fn quitting_drops_pending_prompts_with_a_notice() {
        in_local(async {
            let (mut app, _cmds, _dir) = app();
            app.schedule_cmd("10m rehearse the deploy");
            app.quit();
            assert!(transcript_text(&app).contains("1 scheduled prompt(s) dropped"));
            assert!(app.schedule.is_empty());
        });
    }

    #[test]
    fn an_empty_list_says_so() {
        in_local(async {
            let (mut app, _cmds, _dir) = app();
            app.schedule_cmd("list");
            assert!(transcript_text(&app).contains("no scheduled prompts"));
        });
    }
}
