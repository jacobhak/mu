//! Discover remote usage hosts and query them over host or observer streams.

#[cfg(feature = "local-host")]
use super::{USAGE, UsageArgs, UsageRange, UsageReply, wire_error};
#[cfg(feature = "local-host")]
use crate::{
    attach::{HostCalls, Join, Link, Refused, Who, connect},
    host::{decode, encode, sessions},
};
#[cfg(feature = "local-host")]
use mu_base::{
    config::Configs,
    wire::{History, Role},
};
#[cfg(feature = "local-host")]
use mu_common::paths::Home;
use std::path::PathBuf;
#[cfg(feature = "local-host")]
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime},
};
#[cfg(feature = "local-host")]
use tokio::sync::mpsc::unbounded_channel;

#[cfg(feature = "local-host")]
const WAIT: Duration = Duration::from_secs(75);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Issue {
    Unavailable(&'static str),
    Failed(String),
}

pub const NEEDS_AGENT_OR_REMOTE: &str = "Usage needs a running agent or a newer mu on the remote.";
#[cfg(feature = "local-host")]
const NEEDS_UPDATE: &str = "Update mu on this host to see its usage.";

pub enum Target {
    Host(String),
    Observer { command: String, key: Option<PathBuf> },
    Unavailable(Issue),
}

#[cfg(feature = "local-host")]
pub async fn discover(home: &Home) -> BTreeMap<String, Target> {
    let config_home = home.clone();
    let sources = tokio::task::spawn_blocking(move || Configs::load_in(&config_home).mu.session_sources()).await;
    match sources {
        Ok(sources) => targets(sessions::remote_rows(home, &sources).await),
        Err(e) => BTreeMap::from([("Remote sources".into(), Target::Unavailable(Issue::Failed(e.to_string())))]),
    }
}

#[cfg(feature = "local-host")]
fn targets(remote: sessions::Remote) -> BTreeMap<String, Target> {
    let mut targets: BTreeMap<_, _> =
        remote.host_commands.into_iter().map(|(name, cmd)| (name, Target::Host(cmd))).collect();
    let mut without_attach = Vec::new();
    for row in remote.rows {
        match (row.host, row.attach) {
            (Some(name), Some(command)) => {
                targets.entry(name).or_insert(Target::Observer { command, key: row.state_key.map(PathBuf::from) });
            }
            (Some(name), None) => without_attach.push(name),
            _ => {}
        }
    }
    let other_hosts = remote.targets.into_keys().chain(remote.maintain.into_keys()).chain(remote.complete_hosts);
    for name in other_hosts.chain(without_attach) {
        targets.entry(name).or_insert(Target::Unavailable(Issue::Unavailable(NEEDS_AGENT_OR_REMOTE)));
    }
    targets
}

/// Requires a `LocalSet`. Reports cached limits before requesting a refresh. The callback's boolean marks the final result, including an early failure.
#[cfg(feature = "local-host")]
pub async fn query_link(
    home: Home,
    target: Target,
    range: Option<UsageRange>,
    mut report: impl FnMut(Result<UsageReply, Issue>, bool),
) {
    let (cmd, key, host_only) = match target {
        Target::Host(cmd) => (cmd, None, true),
        Target::Observer { command, key } => (command, key, false),
        Target::Unavailable(why) => return report(Err(why), true),
    };
    let link = Link::new(&home, cmd, key);
    let (notice, _) = unbounded_channel();
    let host = mu_common::host::name();
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let who = Who {
        client: format!("usage-{host}-{}-{stamp}-{n}", std::process::id()),
        host,
        version: env!("CARGO_PKG_VERSION").into(),
    };
    let join = Join {
        reconnect: false,
        take: false,
        role: if host_only { Role::Control } else { Role::Observe },
        attend: false,
        host_only,
        history: History::None,
        deferred_tools: false,
    };
    let (mut conn, info) = match connect(&link, &notice, &who, join).await {
        Ok(connected) => connected,
        Err(e) => return report(Err(refusal(e, host_only)), true),
    };
    if info.profile.as_deref() != home.profile() {
        return report(Err(Issue::Failed("The host uses a different profile.".into())), true);
    }
    if wire_error(USAGE, conn.wire).is_some() {
        return report(Err(Issue::Unavailable(NEEDS_UPDATE)), true);
    }
    let mut calls = HostCalls { conn: &mut conn, next: 0 };
    for refresh_limits in [false, true] {
        let args =
            UsageArgs { range: range.unwrap_or(UsageRange::Hours24), refresh_limits, limits_only: range.is_none() };
        let result = decode(calls.call_with_timeout(USAGE, encode(&args), WAIT).await).map_err(Issue::Failed);
        let done = refresh_limits || result.is_err();
        report(result, done);
        if done {
            break;
        }
    }
}

#[cfg(feature = "local-host")]
fn refusal(refused: Refused, host_only: bool) -> Issue {
    match refused {
        Refused::Failed(why)
            if host_only && why.lines().any(|line| line.trim() == "error: unrecognized subcommand 'host'") =>
        {
            Issue::Unavailable(NEEDS_AGENT_OR_REMOTE)
        }
        Refused::Failed(why) => Issue::Failed(why),
        Refused::Wire(mismatch) if mismatch.agent_behind() => Issue::Unavailable(NEEDS_UPDATE),
        Refused::Wire(_) => Issue::Unavailable("Update mu on this computer to see this host's usage."),
        Refused::Busy { host, .. } => Issue::Failed(format!("Busy with {host}.")),
    }
}

#[cfg(all(test, feature = "local-host"))]
mod tests {
    use super::*;
    use crate::host::HostInfo;
    use crate::host::usage::{UsageStats, UsageTotals};
    use mu_base::wire::{AgentLine, WIRE, to_line};
    use serde_json::json;

    #[test]
    fn a_listed_host_without_a_connection_reports_unavailable_and_finishes() {
        let rt = mu_base::runtime::current_thread_runtime().unwrap();
        rt.block_on(async {
            let remote = sessions::Remote { complete_hosts: ["idle".into()].into(), ..Default::default() };
            let target = targets(remote).remove("idle").unwrap();
            let mut reports = Vec::new();
            query_link(Home::from_env(), target, Some(UsageRange::Days7), |r, final_report| {
                reports.push((r, final_report));
            })
            .await;
            assert_eq!(reports, [(Err(Issue::Unavailable(NEEDS_AGENT_OR_REMOTE)), true)]);
        });
    }

    #[test]
    fn real_connection_failures_are_not_availability_notes() {
        let refused = Refused::Failed("Permission denied".into());
        assert_eq!(refusal(refused, true), Issue::Failed("Permission denied".into()));
        let refused = Refused::Failed("error: unrecognized subcommand 'host'\n\nUsage: mu [OPTIONS] [COMMAND]".into());
        assert_eq!(refusal(refused, true), Issue::Unavailable(NEEDS_AGENT_OR_REMOTE));
        let refused = Refused::Wire(mu_base::wire::WireMismatch { agent: (20, 20), client: (30, 32) });
        assert_eq!(refusal(refused, false), Issue::Unavailable(NEEDS_UPDATE));
    }

    #[test]
    fn a_source_can_supply_a_host_without_an_agent() {
        let rt = mu_base::runtime::current_thread_runtime().unwrap();
        tokio::task::LocalSet::new().block_on(&rt, async {
            let home = Home::from_env();
            let hello = AgentLine::Hello {
                wire: WIRE,
                min_wire: None,
                version: "test".into(),
                host: encode(&HostInfo { profile: home.profile().map(String::from), ..Default::default() }),
                codec: None,
            };
            let reply = |id, total| {
                to_line(&AgentLine::HostReply {
                    id,
                    result: Ok(encode(&UsageReply {
                        host: "empty".into(),
                        limits: None,
                        limits_error: None,
                        stats: UsageStats {
                            totals: UsageTotals { replies: total, ..Default::default() },
                            ..Default::default()
                        },
                    })),
                })
            };
            let cmd = format!(
                "read -r hello; case $hello in *'\"host_only\":true'*) ;; *) exit 1;; esac; \
                 printf '%s\\n' {}; read -r cached; case $cached in *'\"refresh_limits\":false'*) ;; *) exit 1;; esac; \
                 printf '%s\\n' {}; read -r fresh; case $fresh in *'\"refresh_limits\":true'*) ;; *) exit 1;; esac; printf '%s\\n' {}",
                mu_common::text::sh_quote(&to_line(&hello)),
                mu_common::text::sh_quote(&reply(u64::MAX - 1, 1)),
                mu_common::text::sh_quote(&reply(u64::MAX - 2, 2)),
            );
            let line = json!({"remote": "empty", "host": cmd}).to_string();
            let found = sessions::remote_rows(&home, &[vec!["printf".into(), "%s\\n".into(), line]]).await;
            let target = targets(found).remove("empty").expect("sessionless source target");
            let (tx, mut rx) = unbounded_channel();
            query_link(home, target, Some(UsageRange::Days7), move |r, done| {
                tx.send((r, done)).unwrap();
            })
            .await;
            let (cached, done) = rx.try_recv().unwrap();
            assert_eq!(cached.unwrap().stats.totals.replies, 1);
            assert!(!done);
            let (fresh, done) = rx.try_recv().unwrap();
            assert_eq!(fresh.unwrap().stats.totals.replies, 2);
            assert!(done);
        });
    }
}
