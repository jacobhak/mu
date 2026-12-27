//! Hands an action on a held session to its holder, over the holder's socket, so that any host
//! serves `session_action` for live and dormant sessions alike.

use mu_base::lifecycle::{ActionArgs, ActionReply, Refusal, SESSION_ACTION};
use mu_base::wire::{AgentLine, ClientLine, History, MIN_WIRE, Role, WIRE, from_line, to_line};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

/// How long a holder may take; past it the outcome is unknown and a retry reuses the operation.
const TIMEOUT: Duration = Duration::from_secs(10);

pub(super) fn forward(socket: &Path, args: &ActionArgs) -> Result<ActionReply, Refusal> {
    let unreachable = |_| Refusal::Unavailable;
    let stream = UnixStream::connect(socket).map_err(unreachable)?;
    stream.set_read_timeout(Some(TIMEOUT)).map_err(unreachable)?;
    stream.set_write_timeout(Some(TIMEOUT)).map_err(unreachable)?;
    let mut writer = stream.try_clone().map_err(unreachable)?;
    let hello = ClientLine::Hello {
        wire: WIRE,
        min_wire: Some(MIN_WIRE),
        version: String::new(),
        reconnect: false,
        host: String::new(),
        client: String::new(),
        take: false,
        role: Role::Control,
        attend: false,
        host_only: false,
        history: History::None,
        snapshot: false,
        history_checkpoint: None,
        deferred_tools: false,
        codec: None,
    };
    let call = ClientLine::Host {
        id: 1,
        call: SESSION_ACTION.into(),
        args: serde_json::to_value(args).map_err(|_| Refusal::Unavailable)?,
    };
    writer.write_all(format!("{}\n{}\n", to_line(&hello), to_line(&call)).as_bytes()).map_err(unreachable)?;
    for line in BufReader::new(stream).lines() {
        let line = line.map_err(unreachable)?;
        match from_line::<AgentLine>(&line) {
            Ok(AgentLine::Hello { wire, .. }) if wire < mu_base::lifecycle::LIFECYCLE_WIRE => {
                return Err(Refusal::Unsupported);
            }
            Ok(AgentLine::HostReply { id: 1, result }) => {
                let value = result.map_err(|_| Refusal::Unavailable)?;
                return serde_json::from_value(value).map_err(|_| Refusal::Unavailable);
            }
            _ => {}
        }
    }
    Err(Refusal::Unavailable)
}
