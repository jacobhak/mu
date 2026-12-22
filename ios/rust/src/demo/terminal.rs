//! The sample's installer: a command on a pty that prompts, echoes what is typed, reports a resize and ends on
//! `y`, `n` or Ctrl-C. It runs only inside the session that asked for it.

use mu_base::events::PtyInput;

use super::{
    AgentEvent, Entry, Next, Pending, Reply, Session, Step, Timing, ToolOutput, WireEvent, event_line, json, now_ms,
};

const PROMPT: &str = "Install demo-cli into ~/.local/bin? [y/N] ";

pub(super) struct Run {
    request: u64,
    tool: String,
    size: (u16, u16),
    line: String,
    prompted: bool,
    /// Inside an escape sequence: 1 after Esc, 2 after its `[` or `O`.
    escape: u8,
}

pub(super) fn wants(prompt: &str) -> bool {
    prompt.contains("installer") || prompt.contains("terminal")
}

pub(super) fn start(s: &mut Session) {
    let tool = format!("call-{}", s.log.len());
    let args = json!({"command": "./install.sh", "pty": true});
    s.push_event(AgentEvent::ToolStart { id: tool.clone(), name: "bash".into(), args, builtin: true });
    let request = s.take_id();
    let line = event_line(WireEvent::PtyOpen { id: request, tool: tool.clone() });
    s.log.push(Entry { line, request: Some(request) });
    s.pending.push(Pending {
        id: request,
        next: Next::Terminal,
        summary: "Terminal: ./install.sh".into(),
        approval: false,
    });
    s.terminal = Some(Run { request, tool, size: (80, 24), line: String::new(), prompted: false, escape: 0 });
}

pub(super) fn finished(reply: Reply) -> Vec<Step> {
    let how = match reply {
        Reply::Free(text) => text,
        _ => String::new(),
    };
    vec![Step::Text(format!("The installer finished: {how}.")), Step::End { aborted: false }]
}

/// The controller's size answer or resize for terminal `request`.
pub(super) fn size(s: &mut Session, request: u64, size: (u16, u16)) {
    let Some(run) = s.terminal.as_mut().filter(|r| r.request == request) else { return };
    let resized = run.prompted && run.size != size;
    run.size = size;
    let tool = run.tool.clone();
    if !run.prompted {
        run.prompted = true;
        s.push_event(AgentEvent::ToolOutput { id: tool.clone(), chunk: PROMPT.into() });
        s.push_event(AgentEvent::PtyWaiting { id: tool, waiting: true });
    } else if resized {
        let chunk = format!("\r\n[terminal is {}x{}]\r\n{PROMPT}{}", size.0, size.1, run.line);
        s.push_event(AgentEvent::ToolOutput { id: tool, chunk });
    }
}

pub(super) fn input(s: &mut Session, request: u64, input: PtyInput) {
    match input {
        PtyInput::Resize { cols, rows } => size(s, request, (cols, rows)),
        PtyInput::Kill => {
            if s.terminal.as_ref().is_some_and(|r| r.request == request) {
                end(s, "^C\r\n", true, "Closed", true);
            }
        }
        PtyInput::Bytes(bytes) => {
            let Some(run) = s.terminal.as_mut().filter(|r| r.request == request && r.prompted) else { return };
            let mut out = String::new();
            let mut done = None;
            for b in bytes {
                match (run.escape, b) {
                    (1, b'[' | b'O') => {
                        run.escape = 2;
                        out.push(b as char);
                        continue;
                    }
                    (2, final_byte) => {
                        if matches!(final_byte, 0x40..=0x7e) {
                            run.escape = 0;
                        }
                        out.push(b as char);
                        continue;
                    }
                    _ => run.escape = 0,
                }
                match b {
                    b'\r' | b'\n' => {
                        out.push_str("\r\n");
                        match std::mem::take(&mut run.line).trim().to_lowercase().as_str() {
                            "y" | "yes" => {
                                out.push_str("Installing demo-cli… done\r\n");
                                done = Some((false, "Installed demo-cli 1.4 into ~/.local/bin"));
                            }
                            "n" | "no" | "" => {
                                out.push_str("Cancelled; nothing was installed\r\n");
                                done = Some((true, "Cancelled; nothing was installed"));
                            }
                            _ => {
                                out.push_str("Please answer y or n.\r\n");
                                out.push_str(PROMPT);
                            }
                        }
                    }
                    0x7f | 0x08 => {
                        if run.line.pop().is_some() {
                            out.push_str("\x08 \x08");
                        }
                    }
                    0x03 => {
                        out.push_str("^C\r\n");
                        done = Some((true, "Interrupted"));
                    }
                    0x04 if run.line.is_empty() => {
                        out.push_str("\r\n");
                        done = Some((true, "End of input"));
                    }
                    0x20..=0x7e => {
                        run.line.push(b as char);
                        out.push(b as char);
                    }
                    0x1b => {
                        run.escape = 1;
                        out.push_str("^[");
                    }
                    0x00..=0x1f => {
                        out.push('^');
                        out.push((b + 0x40) as char);
                    }
                    _ => {}
                }
                if done.is_some() {
                    break;
                }
            }
            let tool = run.tool.clone();
            if !out.is_empty() {
                s.push_event(AgentEvent::ToolOutput { id: tool, chunk: out });
            }
            if let Some((failed, how)) = done {
                end(s, "", failed, how, true);
            }
        }
    }
}

/// A turn interrupt stops the command; the pending request ends the turn.
pub(super) fn interrupt(s: &mut Session) {
    if s.terminal.is_some() {
        end(s, "^C\r\n", true, "Interrupted", false);
    }
}

/// Ends the command; with `resume` the turn goes on from its result.
fn end(s: &mut Session, tail: &str, failed: bool, how: &str, resume: bool) {
    let Some(run) = s.terminal.take() else { return };
    if !tail.is_empty() {
        s.push_event(AgentEvent::ToolOutput { id: run.tool.clone(), chunk: tail.into() });
    }
    s.push_event(AgentEvent::PtyWaiting { id: run.tool.clone(), waiting: false });
    let output = ToolOutput { is_error: failed, ..ToolOutput::ok(how) };
    s.push_event(AgentEvent::ToolEnd { id: run.tool.clone(), name: "bash".into(), output });
    let timing = Timing::Tool { id: run.tool, started_ms: now_ms() - 6000, duration_ms: Some(6000) };
    s.push_event(AgentEvent::Timing(timing));
    if resume && let Some(at) = s.pending.iter().position(|p| p.id == run.request) {
        s.pending.remove(at);
        s.queue.push_front(super::Work::Resume(Next::Terminal, Reply::Free(how.into())));
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::{MobileClient, Snapshot};

    fn until(client: &MobileClient, ready: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let mut view = client.state.lock().unwrap().session.as_ref().unwrap().view.clone();
        client.runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(8), view.wait_for(ready))
                .await
                .expect("sample did not advance")
                .expect("sample disconnected")
                .clone()
        })
    }

    fn screen(s: &Snapshot) -> String {
        let Some(t) = &s.terminal else { return String::new() };
        let rows: Vec<String> = t.screen.iter().map(|r| r.runs.iter().map(|r| r.text.as_str()).collect()).collect();
        rows.join("\n")
    }

    /// The root client owns the sample host's runtime; keep it with the session.
    fn session() -> (MobileClient, std::sync::Arc<MobileClient>) {
        let root = MobileClient::sample_workspace().unwrap();
        let session = root.session_client().unwrap();
        session.attach("release-docs".into(), false).unwrap();
        until(&session, |s| s.ready && s.control);
        (root, session)
    }

    #[test]
    fn the_installer_prompts_echoes_keys_reports_a_resize_and_ends_on_an_answer() {
        let (_root, session) = session();
        session.prompt("run the installer".into()).unwrap();
        let s = until(&session, |s| screen(s).contains("[y/N]"));
        assert!(s.terminal.as_ref().unwrap().interactive);
        until(&session, |s| s.terminal.as_ref().is_some_and(|t| t.waiting));

        session.terminal_input(b"ye".to_vec()).unwrap();
        session.terminal_input(vec![0x7f]).unwrap();
        session.terminal_input(b"es".to_vec()).unwrap();
        until(&session, |s| screen(s).contains("[y/N] yes"));
        session.terminal_key(crate::terminal::TerminalKey::Up).unwrap();
        until(&session, |s| screen(s).contains("yes^[[A"));
        session.terminal_resize(100, 30).unwrap();
        until(&session, |s| screen(s).contains("[terminal is 100x30]"));

        session.terminal_input(b"\r".to_vec()).unwrap();
        let s = until(&session, |s| s.terminal.as_ref().is_some_and(|t| t.closed));
        assert_eq!(s.terminal.unwrap().status, "The command finished");
        until(&session, |s| {
            s.rows.iter().any(|r| r.text.ends_with("The installer finished: Installed demo-cli 1.4 into ~/.local/bin."))
        });
        session.terminal_dismiss().unwrap();
        until(&session, |s| s.terminal.is_none());
    }

    #[test]
    fn ctrl_c_and_close_end_the_installer_and_the_turn() {
        let (_root, session) = session();
        session.prompt("open a terminal".into()).unwrap();
        until(&session, |s| screen(s).contains("[y/N]"));
        session.terminal_interrupt().unwrap();
        let s = until(&session, |s| s.terminal.as_ref().is_some_and(|t| t.closed));
        assert!(screen(&s).contains("^C"));
        until(&session, |s| s.rows.iter().any(|r| r.text.contains("The installer finished: Interrupted")));
        session.terminal_dismiss().unwrap();

        session.prompt("run the installer again".into()).unwrap();
        until(&session, |s| screen(s).contains("[y/N]") && s.terminal.as_ref().is_some_and(|t| !t.closed));
        session.terminal_close().unwrap();
        let s = until(&session, |s| s.terminal.as_ref().is_some_and(|t| t.closed));
        assert_eq!(s.terminal.unwrap().status, "The command was closed");
    }
}
