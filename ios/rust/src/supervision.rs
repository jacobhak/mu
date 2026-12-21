//! Concurrent sessions and what a host reports about usage.

use std::sync::Arc;

use mu_front::host::usage::{USAGE, UsageArgs, UsageRange, UsageReply};

use crate::{MobileClient, MobileError, failed};

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct UsageLine {
    pub name: String,
    pub replies: u64,
    pub tokens: u64,
    pub cost: f64,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct LimitLine {
    pub account: String,
    pub label: String,
    /// 0 to 100 and beyond when over the limit; none when the provider gave no fraction.
    pub used_percent: Option<f64>,
    /// Unix milliseconds.
    pub resets_at: Option<i64>,
}

/// The last seven days of the profile the host serves, as the host reports them.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct UsageSummary {
    pub host: String,
    pub replies: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub cost: f64,
    pub unpriced_replies: u64,
    pub models: Vec<UsageLine>,
    pub limits: Vec<LimitLine>,
    pub limits_error: String,
}

const MAX_LINES: usize = 20;

fn summarize(reply: UsageReply) -> UsageSummary {
    let totals = reply.stats.totals;
    let mut models: Vec<_> = reply
        .stats
        .models
        .iter()
        .map(|m| UsageLine {
            name: format!("{}/{}", m.provider, m.model.strip_prefix(&format!("{}/", m.provider)).unwrap_or(&m.model)),
            replies: m.totals.replies,
            tokens: u64::try_from(m.totals.total_tokens()).unwrap_or(u64::MAX),
            cost: m.totals.cost,
        })
        .collect();
    models.sort_by(|a, b| b.cost.total_cmp(&a.cost).then(b.tokens.cmp(&a.tokens)));
    models.truncate(MAX_LINES);
    let limits = reply
        .limits
        .iter()
        .flat_map(|snapshot| &snapshot.accounts)
        .flat_map(|account| {
            let who = account.account_label.clone().unwrap_or_else(|| account.provider.clone());
            account.limits.iter().map(move |l| LimitLine {
                account: who.clone(),
                label: match &l.window_label {
                    Some(window) => format!("{} · {window}", l.label),
                    None => l.label.clone(),
                },
                used_percent: l.used_fraction.map(|f| (f * 1000.0).round() / 10.0),
                resets_at: l.resets_at,
            })
        })
        .take(MAX_LINES)
        .collect();
    UsageSummary {
        host: reply.host,
        replies: totals.replies,
        input: totals.input,
        output: totals.output,
        cache_read: totals.cache_read,
        cache_write: totals.cache_write,
        cost: totals.cost,
        unpriced_replies: totals.unpriced_replies,
        models,
        limits,
        limits_error: reply.limits_error.unwrap_or_default(),
    }
}

/// Formats a quota reset timestamp (Unix ms) relative to `now_ms`, matching desktop usage view.
#[uniffi::export]
pub fn format_usage_reset(resets_at: Option<i64>, now_ms: i64) -> Option<String> {
    mu_front::host::usage::view::reset(resets_at, now_ms).map(|text| {
        let mut chars = text.chars();
        chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
    })
}

#[uniffi::export]
impl MobileClient {
    /// Shares the runtime and SSH transport, not the attachment, input or snapshot. The route stays fixed even
    /// when the parent switches destinations.
    pub fn session_client(&self) -> Result<Arc<MobileClient>, MobileError> {
        let host = self.host()?;
        let client =
            Self { state: std::sync::Mutex::default(), identity: self.identity.clone(), runtime: self.runtime.clone() };
        client.state.lock().unwrap().host = Some(host);
        Ok(Arc::new(client))
    }

    /// Usage over the last seven days, where the host or the attached agent supports the call.
    pub fn usage(&self) -> Result<UsageSummary, MobileError> {
        let args =
            serde_json::to_value(UsageArgs { range: UsageRange::Days7, refresh_limits: true }).map_err(failed)?;
        self.host_answer::<UsageReply>(USAGE, args).map(summarize)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::Duration;

    use mu_base::events::{AgentEvent, Command};
    use mu_base::wire::{AgentLine, ClientLine, MIN_WIRE, WIRE, WireEvent, event_line, from_line, to_line};
    use mu_front::host::usage::{LimitsSnapshot, UsageModel, UsageStats, UsageTotals};
    use mu_testutil::wait_until;
    use russh::keys::{Algorithm, HashAlg, PrivateKey};
    use russh::server::{self, Auth, Server as _, Session, VerifiedPublicKey};
    use russh::{Channel, ChannelId};
    use tokio::net::TcpListener;
    use tokio::sync::mpsc;

    use super::*;
    use crate::Route;

    /// Which agent's attach stream received which prompts, and which streams ever opened.
    #[derive(Default)]
    struct Log {
        logins: usize,
        prompts: HashMap<String, Vec<String>>,
        attached: Vec<String>,
    }

    #[derive(Clone)]
    struct Host(Arc<Mutex<Log>>);

    impl server::Server for Host {
        type Handler = Conn;
        fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Conn {
            Conn { log: self.0.clone(), stdin: HashMap::new() }
        }
    }

    struct Conn {
        log: Arc<Mutex<Log>>,
        stdin: HashMap<ChannelId, mpsc::Sender<Vec<u8>>>,
    }

    impl server::Handler for Conn {
        type Error = russh::Error;

        async fn auth_publickey(&mut self, user: &str, _: VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
            self.log.lock().unwrap().logins += 1;
            Ok(if user == "tester" { Auth::Accept } else { Auth::reject() })
        }

        async fn channel_open_session(
            &mut self,
            _: Channel<server::Msg>,
            reply: server::ChannelOpenHandle,
            _: &mut Session,
        ) -> Result<(), Self::Error> {
            reply.accept().await;
            Ok(())
        }

        async fn exec_request(
            &mut self,
            channel: ChannelId,
            data: &[u8],
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            let command = String::from_utf8_lossy(data).into_owned();
            if command.contains("agent list") {
                session.channel_success(channel)?;
                session.data(channel, br#"{"sources":false,"agents":[]}"#.to_vec())?;
                let handle = session.handle();
                tokio::spawn(async move {
                    let _ = handle.exit_status_request(channel, 0).await;
                    let _ = handle.eof(channel).await;
                    let _ = handle.close(channel).await;
                });
                return Ok(());
            }
            let agent = if let Some((_, rest)) = command.split_once("attach --stdio '") {
                let agent = rest.trim_end_matches('\'').to_owned();
                self.log.lock().unwrap().attached.push(agent.clone());
                Some(agent)
            } else if command.contains("host --stdio") {
                None
            } else {
                session.channel_failure(channel)?;
                return Ok(());
            };
            session.channel_success(channel)?;
            let (tx, rx) = mpsc::channel(16);
            self.stdin.insert(channel, tx);
            let handle = session.handle();
            let log = self.log.clone();
            tokio::spawn(async move {
                let _ = serve(rx, &handle, channel, agent, log).await;
                let _ = handle.eof(channel).await;
                let _ = handle.close(channel).await;
            });
            Ok(())
        }

        async fn data(&mut self, channel: ChannelId, data: &[u8], _: &mut Session) -> Result<(), Self::Error> {
            if let Some(tx) = self.stdin.get(&channel) {
                let _ = tx.send(data.to_vec()).await;
            }
            Ok(())
        }

        async fn channel_eof(&mut self, channel: ChannelId, _: &mut Session) -> Result<(), Self::Error> {
            self.stdin.remove(&channel);
            Ok(())
        }
    }

    /// A host with cached and fresh limits, or an attached agent that echoes prompts.
    async fn serve(
        mut rx: mpsc::Receiver<Vec<u8>>,
        handle: &server::Handle,
        channel: ChannelId,
        agent: Option<String>,
        log: Arc<Mutex<Log>>,
    ) -> anyhow::Result<()> {
        let send = |line: String| async move { handle.data(channel, format!("{line}\n").into_bytes()).await };
        let mut buf = Vec::new();
        while let Some(chunk) = rx.recv().await {
            buf.extend(chunk);
            while let Some(i) = buf.iter().position(|b| *b == b'\n') {
                let line = String::from_utf8(buf.drain(..=i).collect())?;
                match from_line::<ClientLine>(line.trim_end())? {
                    ClientLine::Hello { .. } => {
                        let hello = AgentLine::Hello {
                            wire: WIRE,
                            min_wire: Some(MIN_WIRE),
                            version: "t".into(),
                            host: serde_json::json!({}),
                        };
                        let _ = send(to_line(&hello)).await;
                        if agent.is_none() {
                            continue;
                        }
                        let role = AgentEvent::Role { control: true, controller: None };
                        let _ = send(event_line(WireEvent::Event(role))).await;
                        let _ = send(event_line(WireEvent::CaughtUp)).await;
                    }
                    ClientLine::Host { id, args, .. } => {
                        let used = if args["refresh_limits"] == true { 0.75 } else { 0.25 };
                        let reply = serde_json::json!({
                            "stats": UsageStats::default(), "host": "box",
                            "limits": {"fetched_at": 0, "accounts": [{
                                "source": "codex", "fetched_at": 0, "provider": "claude-code",
                                "account_label": "dev@example.com",
                                "limits": [{"id": "claude-code-5h", "label": "Claude Code", "window_label": "5h",
                                            "used_fraction": used, "resets_at": 1797869400000_i64}],
                            }]},
                        });
                        let _ = send(to_line(&AgentLine::HostReply { id, result: Ok(reply) })).await;
                    }
                    ClientLine::Message { id, command: Command::Prompt(input) } => {
                        let agent = agent.as_ref().unwrap();
                        log.lock().unwrap().prompts.entry(agent.clone()).or_default().push(input.text.clone());
                        let _ = send(to_line(&AgentLine::Receipt { id, accepted: true })).await;
                        let reply = AgentEvent::Text(format!("{agent} heard {}", input.text));
                        let _ = send(event_line(WireEvent::Event(AgentEvent::user_prompt(input.text)))).await;
                        let _ = send(event_line(WireEvent::Event(reply))).await;
                    }
                    ClientLine::Detach => return Ok(()),
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn connected() -> (tokio::runtime::Runtime, Arc<Mutex<Log>>, MobileClient) {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let pin = host_key.public_key().fingerprint(HashAlg::Sha256).to_string();
        let config = Arc::new(server::Config {
            keys: vec![host_key],
            auth_rejection_time: Duration::from_millis(1),
            auth_rejection_time_initial: Some(Duration::ZERO),
            ..Default::default()
        });
        let listener = rt.block_on(TcpListener::bind(("127.0.0.1", 0))).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut host = Host(Arc::default());
        let log = host.0.clone();
        rt.spawn(async move {
            let _ = host.run_on_socket(config, &listener).await;
        });
        let client = MobileClient::new().unwrap();
        client.connect("127.0.0.1".into(), port, "tester".into(), pin, String::new()).unwrap();
        (rt, log, client)
    }

    #[test]
    fn two_sessions_receive_only_their_own_input_and_one_ending_leaves_the_other_working() {
        let (rt, log, parent) = connected();
        let wait = |what: &str, ready: &mut dyn FnMut() -> bool| rt.block_on(wait_until(what, ready));
        let prompts = |agent: &str| log.lock().unwrap().prompts.get(agent).cloned().unwrap_or_default();
        let texts = |c: &MobileClient| c.snapshot().rows.into_iter().map(|r| r.text).collect::<Vec<_>>();

        let (a, b) = (parent.session_client().unwrap(), parent.session_client().unwrap());
        a.attach("alpha".into(), false).unwrap();
        b.attach("beta".into(), false).unwrap();
        wait("both sessions ready", &mut || a.snapshot().ready && b.snapshot().ready);

        a.prompt("for alpha".into()).unwrap();
        b.prompt("for beta".into()).unwrap();
        a.prompt("alpha again".into()).unwrap();
        wait("every prompt delivered", &mut || prompts("alpha").len() == 2 && prompts("beta").len() == 1);
        assert_eq!(prompts("alpha"), ["for alpha", "alpha again"]);
        assert_eq!(prompts("beta"), ["for beta"]);
        wait("both transcripts", &mut || texts(&a).len() == 4 && texts(&b).len() == 2);
        assert_eq!(texts(&a), ["for alpha", "alpha heard for alpha", "alpha again", "alpha heard alpha again"]);
        assert_eq!(texts(&b), ["for beta", "beta heard for beta"]);
        assert_eq!(log.lock().unwrap().attached.len(), 2);

        // The parent never attached, so it cannot send; ending one session leaves the other attached and in control.
        assert!(parent.prompt("nobody".into()).is_err());
        a.detach();
        assert!(a.prompt("lost".into()).is_err());
        assert!(!a.snapshot().ready);
        assert!(b.snapshot().ready && b.snapshot().control);
        b.prompt("still beta".into()).unwrap();
        wait("beta's last prompt", &mut || prompts("beta").len() == 2);
        assert_eq!(prompts("beta"), ["for beta", "still beta"]);
        assert_eq!(prompts("alpha"), ["for alpha", "alpha again"]);

        b.suspend().unwrap();
        assert!(b.snapshot().paused && !b.snapshot().ready);
        b.resume().unwrap();
        wait("resumed", &mut || b.snapshot().ready && b.snapshot().control);
        assert_eq!(log.lock().unwrap().attached.len(), 3);
        assert_eq!(log.lock().unwrap().logins, 1, "discovery, both panes and resume share one SSH login");

        // A session keeps the destination it was created for when the parent chooses another.
        let before = parent.host().unwrap();
        parent.state.lock().unwrap().host = Some(Arc::new(before.at(Route::Remote("elsewhere".into()))));
        assert_eq!(b.host().unwrap().route, Route::Direct);
        assert_eq!(parent.session_client().unwrap().host().unwrap().route, Route::Remote("elsewhere".into()));
    }

    #[test]
    fn a_session_client_needs_a_chosen_host() {
        let error = MobileClient::new().unwrap().session_client().err().unwrap();
        assert!(error.to_string().contains("host"));
    }

    #[test]
    fn usage_refreshes_limits_instead_of_returning_the_cached_value() {
        let (_rt, _, client) = connected();
        let summary = client.usage().unwrap();
        let row = &summary.limits[0];
        assert_eq!(row.account, "dev@example.com");
        assert_eq!(row.label, "Claude Code · 5h");
        assert_eq!(row.used_percent, Some(75.0));
        assert_eq!(row.resets_at, Some(1_797_869_400_000));
    }

    #[test]
    fn usage_becomes_totals_costliest_models_first_and_limit_percentages() {
        let totals = |replies, cost| UsageTotals { replies, input: 10, output: 5, cost, ..Default::default() };
        let reply = UsageReply {
            stats: UsageStats {
                totals: totals(3, 1.5),
                models: vec![
                    UsageModel { provider: "p".into(), model: "p/cheap".into(), totals: totals(2, 0.5) },
                    UsageModel { provider: "p".into(), model: "dear".into(), totals: totals(1, 1.0) },
                ],
                ..Default::default()
            },
            limits: Some(LimitsSnapshot { fetched_at: 0, accounts: Vec::new() }),
            limits_error: Some("expired".into()),
            host: "box".into(),
        };
        let s = summarize(reply);
        assert_eq!((s.host.as_str(), s.replies, s.cost, s.limits_error.as_str()), ("box", 3, 1.5, "expired"));
        assert_eq!(s.models.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["p/dear", "p/cheap"]);
        assert_eq!(s.models[0].tokens, 15);
    }

    #[test]
    fn format_usage_reset_matches_desktop_relative_format() {
        const NOW: i64 = 1_797_853_352_000;
        const MINUTE: i64 = 60_000;
        const HOUR: i64 = 60 * MINUTE;
        const DAY: i64 = 24 * HOUR;

        assert_eq!(format_usage_reset(None, NOW), None);
        assert_eq!(format_usage_reset(Some(NOW), NOW).as_deref(), Some("Reset due"));
        assert_eq!(format_usage_reset(Some(NOW - 5_000), NOW).as_deref(), Some("Reset due"));
        assert_eq!(format_usage_reset(Some(NOW + 9_000), NOW).as_deref(), Some("Resets in 9s"));
        assert_eq!(format_usage_reset(Some(NOW + 15 * MINUTE), NOW).as_deref(), Some("Resets in 15m"));
        assert_eq!(format_usage_reset(Some(NOW + 4 * HOUR + 30 * MINUTE), NOW).as_deref(), Some("Resets in 4h 30m"));
        assert_eq!(format_usage_reset(Some(NOW + 5 * DAY + 4 * HOUR), NOW).as_deref(), Some("Resets in 5d 4h"));
    }
}
