//! The agent socket's live schedule. In a terminal-hosted run, the TUI drives the shared deadlines.

use super::Server;
use mu_base::events::{AgentEvent, Command};
use mu_front::host::schedule::Request;
use mu_tui::host::Reply;
use std::time::Instant;

impl Server {
    pub(super) fn schedule_call(&self, args: serde_json::Value, wire: u32, control: bool) -> Reply {
        let request = Request::from_call(args, wire, control)?;
        if self.locked {
            return Err("Unlock the agent to read or change scheduled prompts".into());
        }
        let mut rows = self.schedule.call(request, Instant::now())?;
        for row in &mut rows {
            row.prompt = mu_base::secrets::redact(&row.prompt, &self.cwd).text;
        }
        Ok(mu_front::host::encode(&rows))
    }

    pub(super) fn schedule_event(&mut self, ev: &AgentEvent) {
        if matches!(ev, AgentEvent::TurnEnd { .. }) {
            self.schedule_sent = false;
        }
    }

    pub(super) fn schedule_deliver(&mut self) {
        if self.locked || self.schedule_sent || self.catchup.turn_base().is_some() {
            return;
        }
        if let Some(prompt) = self.schedule.take_due() {
            self.schedule_sent = self.cmd.send(Command::Prompt(prompt.into())).is_ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Hello, MuAgent, MuNotify, Role, unbounded_channel};
    use super::*;
    use mu_base::wire::{AgentLine, ClientLine, History, from_line};
    use mu_front::host::{
        HostInfo,
        remote::RemoteHost,
        schedule::{CALL, OBSERVER_ERROR, WIRE},
    };
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn schedule_live_host_waits_for_the_turn_and_only_sends_one_due_prompt_at_a_time() {
        let (cmd, mut commands) = unbounded_channel();
        let mut server =
            Server::new(RemoteHost::new(HostInfo::default()), cmd, MuAgent::default(), MuNotify::default());
        let [mut control, mut observer] = [(1, Role::Control), (2, Role::Observe)].map(|(id, role)| {
            let (writer, mut reader) = unbounded_channel();
            let hello = Hello {
                wire: WIRE,
                client: id.to_string(),
                host: String::new(),
                role,
                attend: false,
                history: History::None,
                snapshot: false,
                history_checkpoint: None,
                deferred_tools: false,
                codec: None,
            };
            server.join(id, hello, writer, tokio::sync::oneshot::channel().1);
            while reader.try_recv().is_ok() {}
            reader
        });
        let create = |prompt| json!({"action":"create","delay":"1m","prompt":prompt});
        let call = |server: &mut Server, conn, args, reader: &mut tokio::sync::mpsc::UnboundedReceiver<String>| {
            server.on_line(conn, ClientLine::Host { id: 1, call: CALL.into(), args });
            match from_line::<AgentLine>(&reader.try_recv().unwrap()).unwrap() {
                AgentLine::HostReply { id: 1, result } => result,
                _ => panic!("expected a schedule reply"),
            }
        };
        assert_eq!(call(&mut server, 2, create("not allowed"), &mut observer).unwrap_err(), OBSERVER_ERROR);
        assert_eq!(call(&mut server, 2, json!({"action":"list"}), &mut observer).unwrap(), json!([]));
        call(&mut server, 1, create("/literal"), &mut control).unwrap();
        call(&mut server, 1, create("second"), &mut control).unwrap();
        let now = Instant::now();
        server.on_event(AgentEvent::TurnMark { leaf: None });
        server.on_event(AgentEvent::TurnStart);
        server.schedule.mark_due(now + Duration::from_secs(61));
        server.schedule_deliver();
        assert!(commands.try_recv().is_err());
        server.on_event(AgentEvent::TurnEnd { aborted: false });
        server.schedule_deliver();
        server.schedule_deliver();
        assert!(matches!(commands.try_recv(), Ok(Command::Prompt(p)) if p.text == "/literal"));
        assert!(commands.try_recv().is_err());
        server.on_event(AgentEvent::TurnMark { leaf: None });
        server.on_event(AgentEvent::TurnStart);
        server.on_event(AgentEvent::TurnEnd { aborted: false });
        server.schedule_deliver();
        assert!(matches!(commands.try_recv(), Ok(Command::Prompt(p)) if p.text == "second"));
        assert!(server.schedule.is_empty());
    }
}
