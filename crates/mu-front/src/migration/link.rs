use super::{METHOD, WIRE as MOVE_WIRE};
use crate::attach::{Conn, Join, Link, Refused, Who, connect};
use crate::host::sessions::{Remote, remote_rows};
use anyhow::{Result, anyhow, bail, ensure};
use mu_base::config::Configs;
use mu_base::wire::{AgentLine, ClientLine, History, Role};
use mu_common::paths::Home;
use mu_common::text::sh_quote;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::mpsc::unbounded_channel;
use tokio::time::timeout;

const OPEN_WAIT: Duration = Duration::from_secs(35);
const CALL_WAIT: Duration = Duration::from_secs(120);

pub(super) struct Peer {
    name: String,
    conn: Option<Conn>,
    next: u64,
}

impl Peer {
    pub(super) async fn open(home: &Home, name: &str) -> Result<Self> {
        let command = if name == "local" {
            let home = home.clone();
            tokio::task::spawn_blocking(move || local_command(&home))
                .await
                .map_err(|e| anyhow!("could not resolve local mu: {e}"))??
        } else {
            host_command(&discover(home).await?, name)?.to_owned()
        };
        Self::open_link(home, name, command).await
    }

    async fn open_link(home: &Home, name: &str, command: String) -> Result<Self> {
        let link = Link::new(home, command, None);
        let (notice, _) = unbounded_channel();
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let host = mu_common::host::name();
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let who = Who {
            client: format!("move-{host}-{}-{n}", std::process::id()),
            host,
            version: env!("CARGO_PKG_VERSION").into(),
        };
        let join = Join {
            reconnect: false,
            take: false,
            role: Role::Control,
            attend: false,
            host_only: true,
            history: History::None,
            deferred_tools: false,
        };
        let (conn, info) = timeout(OPEN_WAIT, connect(&link, &notice, &who, join))
            .await
            .map_err(|_| anyhow!("{name}: timed out connecting to the host process"))?
            .map_err(|e| {
                let why = match e {
                    Refused::Failed(why) => why,
                    Refused::Wire(mismatch) => mismatch.to_string(),
                    Refused::Busy { host, .. } => format!("expected a host process, but an agent is busy with {host}"),
                };
                anyhow!("{name}: {why}")
            })?;
        ensure!(info.profile.as_deref() == home.profile(), "{name}: the host uses a different profile");
        ensure!(
            conn.wire >= MOVE_WIRE,
            "{name}: session move requires wire {MOVE_WIRE} (negotiated {}); update mu on both hosts",
            conn.wire
        );
        Ok(Self { name: name.into(), conn: Some(conn), next: 0 })
    }

    pub(super) async fn call(&mut self, request: Value) -> Result<Value> {
        let name = &self.name;
        // A cancelled or timed-out call may already have taken effect. Never reuse that stream or retry.
        let mut conn = self.conn.take().ok_or_else(|| anyhow!("{name}: session move connection is closed"))?;
        self.next += 1;
        let id = u64::MAX - self.next;
        conn.out
            .send(ClientLine::Host { id, call: METHOD.into(), args: request })
            .map_err(|_| anyhow!("{name}: session move connection is closed"))?;
        let reply = timeout(CALL_WAIT, async {
            while let Some(line) = conn.recv().await {
                match line {
                    AgentLine::HostReply { id: reply, result } if reply == id => return Ok(result),
                    AgentLine::Error(why) => bail!("{name}: {why}"),
                    _ => {}
                }
            }
            bail!("{name}: host closed the connection before replying to session_move")
        })
        .await
        .map_err(|_| anyhow!("{name}: timed out waiting for session_move; the host may have acted"))??;
        self.conn = Some(conn);
        reply.map_err(|why| anyhow!("{name}: {why}"))
    }
}

async fn discover(home: &Home) -> Result<Remote> {
    let config_home = home.clone();
    let sources = tokio::task::spawn_blocking(move || Configs::load_in(&config_home).mu.session_sources())
        .await
        .map_err(|e| anyhow!("could not load configured session sources: {e}"))?;
    Ok(remote_rows(home, &sources).await)
}

fn host_command<'a>(remote: &'a Remote, name: &str) -> Result<&'a str> {
    remote.host_commands.get(name).map(String::as_str).ok_or_else(|| {
        anyhow!("{name}: no trusted host command from the configured session sources; check [remote.NAME] in config.toml, connectivity and the remote's mu version")
    })
}

pub(super) async fn target(home: &Home, name: &str) -> Result<Vec<String>> {
    ensure!(name != "local", "local is not a named remote");
    let mut remote = discover(home).await?;
    host_command(&remote, name)?;
    remote.targets.remove(name).ok_or_else(|| anyhow!("{name}: the remote does not advertise an agent start command"))
}

fn local_command(home: &Home) -> Result<String> {
    let bin = std::env::var_os("MU_BIN")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok()?.parent().map(|dir| dir.join("mu")).filter(|p| p.is_file()))
        .unwrap_or_else(|| PathBuf::from("mu"));
    let bin = sh_quote(bin.to_str().ok_or_else(|| anyhow!("local mu executable path is not UTF-8"))?);
    let root = sh_quote(home.dir().to_str().ok_or_else(|| anyhow!("local home path is not UTF-8"))?);
    let state = sh_quote(home.mu_home().to_str().ok_or_else(|| anyhow!("local mu home path is not UTF-8"))?);
    Ok(format!("HOME={root} MU_HOME={state} exec {bin} host --stdio"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::HostInfo;
    use mu_base::wire::{WIRE, to_line};
    use serde_json::json;

    fn greeting(wire: u32, profile: Option<String>) -> String {
        let hello = AgentLine::Hello {
            wire,
            min_wire: None,
            version: "test".into(),
            host: serde_json::to_value(HostInfo { profile, ..Default::default() }).unwrap(),
            codec: None,
        };
        format!(
            "IFS= read -r hello; case $hello in *'\"host_only\":true'*) ;; *) exit 1;; esac; printf '%s\\n' {};",
            sh_quote(&to_line(&hello)),
        )
    }

    #[test]
    fn moves_use_one_host_stream_and_pass_request_as_args() {
        let rt = mu_base::runtime::current_thread_runtime().unwrap();
        tokio::task::LocalSet::new().block_on(&rt, async {
            let home = Home::at("/test").with_profile(Some("work".into()));
            let mut command = greeting(WIRE, Some("work".into()));
            let requests = [json!({"op":"start", "data":"$*\n'"}), json!({"op":"status"})];
            let ends = [Err("not ready".to_string()), Ok(json!({"ready":true}))];
            for (n, (args, result)) in requests.iter().zip(ends).enumerate() {
                let id = u64::MAX - (n as u64 + 1);
                let call = to_line(&ClientLine::Host { id, call: "session_move".into(), args: args.clone() });
                let reply = to_line(&AgentLine::HostReply { id, result });
                command.push_str(&format!(
                    " IFS= read -r call && [ \"$call\" = {} ] || exit 1; printf '%s\\n' {};",
                    sh_quote(&call),
                    sh_quote(&reply),
                ));
            }
            let mut peer = Peer::open_link(&home, "test", command).await.unwrap();
            assert_eq!(peer.call(requests[0].clone()).await.unwrap_err().to_string(), "test: not ready");
            assert_eq!(peer.call(requests[1].clone()).await.unwrap(), json!({"ready":true}));
            assert!(peer.call(json!(null)).await.unwrap_err().to_string().contains("closed"));
            assert_eq!(
                peer.call(json!(null)).await.unwrap_err().to_string(),
                "test: session move connection is closed"
            );
        });
    }

    #[test]
    fn rejects_wrong_profile_and_pre_move_wire_during_hello() {
        let rt = mu_base::runtime::current_thread_runtime().unwrap();
        tokio::task::LocalSet::new().block_on(&rt, async {
            let home = Home::at("/test").with_profile(Some("work".into()));
            for (wire, profile, expected) in [(WIRE, "other", "different profile"), (33, "work", "requires wire 34")] {
                let error = Peer::open_link(&home, "test", greeting(wire, Some(profile.into()))).await.err().unwrap();
                assert!(error.to_string().contains(expected), "{error}");
            }
        });
    }

    #[test]
    fn an_attach_row_or_start_command_does_not_authorize_a_move() {
        let rt = mu_base::runtime::current_thread_runtime().unwrap();
        rt.block_on(async {
            let home = Home::from_env();
            let lines = [
                json!({"id":"a", "host":"named", "attach":["observer"]}),
                json!({"remote":"named", "new":["start"]}),
                json!({"remote":"trusted", "host":["host"], "new":["start"]}),
            ];
            let records = lines.map(|v| v.to_string()).join("\n");
            let remote = remote_rows(&home, &[vec!["printf".into(), "%s\\n".into(), records]]).await;
            assert!(remote.rows.iter().any(|row| row.host.as_deref() == Some("named") && row.attach.is_some()));
            assert!(remote.targets.contains_key("named"));
            assert!(host_command(&remote, "named").is_err());
            assert_eq!(host_command(&remote, "trusted").unwrap(), "'host'");
        });
    }
}
