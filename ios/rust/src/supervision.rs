//! Concurrent sessions and what a host reports about usage.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use mu_front::host::usage::view::{self as usage_view, Metric};
use mu_front::host::usage::{USAGE, UsageArgs, UsageRange, UsageReply};

use crate::{MobileClient, MobileError, failed};

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum MobileUsageRange {
    Hours24,
    Days7,
    Days30,
    Days90,
}

impl From<MobileUsageRange> for UsageRange {
    fn from(range: MobileUsageRange) -> Self {
        match range {
            MobileUsageRange::Hours24 => Self::Hours24,
            MobileUsageRange::Days7 => Self::Days7,
            MobileUsageRange::Days30 => Self::Days30,
            MobileUsageRange::Days90 => Self::Days90,
        }
    }
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct UsageModelRow {
    pub model: String,
    pub provider: String,
    pub replies: u64,
    pub unpriced_replies: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub total_input: u64,
    pub total_tokens: u64,
    pub cost: f64,
    pub cost_text: String,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct UsagePoint {
    /// UTC bucket start, Unix seconds.
    pub timestamp_sec: f64,
    /// Cost in USD.
    pub cost: f64,
    /// Total tokens in millions, matching desktop's trend chart scale.
    pub tokens_millions: f64,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct LimitLine {
    pub label: String,
    /// 0 to 100 and beyond when over the limit; none when the provider gave no fraction.
    pub used_percent: Option<f64>,
    /// Unix milliseconds.
    pub resets_at: Option<i64>,
    pub status: Option<String>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct UsageAccount {
    pub provider: String,
    pub plan: Option<String>,
    pub account_label: Option<String>,
    pub limits: Vec<LimitLine>,
}

/// Profile usage and account limits for a selected range, as the host reports them.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct UsageSummary {
    pub host: String,
    pub range: MobileUsageRange,
    pub replies: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub total_input: u64,
    pub total_tokens: u64,
    pub cost: f64,
    pub unpriced_replies: u64,
    pub unpriced_note: Option<String>,
    pub models: Vec<UsageModelRow>,
    pub series: Vec<UsagePoint>,
    /// Unix milliseconds of the last limits refresh, if limits were returned.
    pub limits_fetched_at: Option<i64>,
    pub accounts: Vec<UsageAccount>,
    pub limits_error: String,
}

fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn summarize(reply: UsageReply, range: MobileUsageRange, now_ms: i64) -> UsageSummary {
    let totals = reply.stats.totals;
    let mut models: Vec<_> = reply
        .stats
        .models
        .iter()
        .map(|m| UsageModelRow {
            model: m.model.clone(),
            provider: m.provider.clone(),
            replies: m.totals.replies,
            unpriced_replies: m.totals.unpriced_replies,
            input: m.totals.input,
            output: m.totals.output,
            cache_read: m.totals.cache_read,
            cache_write: m.totals.cache_write,
            total_input: u64::try_from(m.totals.total_input_tokens()).unwrap_or(u64::MAX),
            total_tokens: u64::try_from(m.totals.total_tokens()).unwrap_or(u64::MAX),
            cost: m.totals.cost,
            cost_text: usage_view::model_cost(m.totals),
        })
        .collect();
    models.sort_by(|a, b| b.cost.total_cmp(&a.cost).then(b.total_tokens.cmp(&a.total_tokens)));

    let host_range = UsageRange::from(range);
    let span_sec = if host_range == UsageRange::Hours24 { 3_600 } else { 86_400 };
    let cost_values = usage_view::series(&reply.stats, host_range, now_ms, Metric::Cost);
    let token_values = usage_view::series(&reply.stats, host_range, now_ms, Metric::Tokens);
    let first = now_ms.div_euclid(span_sec * 1_000) - (cost_values.len() as i64 - 1);
    let series = cost_values
        .into_iter()
        .zip(token_values)
        .enumerate()
        .map(|(i, (cost, tokens))| UsagePoint {
            timestamp_sec: ((first + i as i64) * span_sec) as f64,
            cost,
            tokens_millions: tokens / 1e6,
        })
        .collect();

    let limits_fetched_at = reply.limits.as_ref().map(|snapshot| snapshot.fetched_at);
    let accounts = reply
        .limits
        .iter()
        .flat_map(|snapshot| &snapshot.accounts)
        .map(|account| UsageAccount {
            provider: account.provider.clone(),
            plan: account.plan.clone(),
            account_label: account.account_label.clone(),
            limits: account
                .limits
                .iter()
                .map(|l| LimitLine {
                    label: usage_view::limit_label(l, account.source),
                    used_percent: l.used_fraction.filter(|f| f.is_finite()).map(|f| (f * 1000.0).round() / 10.0),
                    resets_at: l.resets_at,
                    status: l.status.as_deref().map(sentence),
                })
                .collect(),
        })
        .collect();

    UsageSummary {
        host: reply.host,
        range,
        replies: totals.replies,
        input: totals.input,
        output: totals.output,
        cache_read: totals.cache_read,
        cache_write: totals.cache_write,
        total_input: u64::try_from(totals.total_input_tokens()).unwrap_or(u64::MAX),
        total_tokens: u64::try_from(totals.total_tokens()).unwrap_or(u64::MAX),
        cost: totals.cost,
        unpriced_replies: totals.unpriced_replies,
        unpriced_note: usage_view::unpriced_note(totals.unpriced_replies),
        models,
        series,
        limits_fetched_at,
        accounts,
        limits_error: reply.limits_error.unwrap_or_default(),
    }
}

/// Formats a quota reset timestamp (Unix ms) relative to `now_ms`, matching desktop usage view.
#[uniffi::export]
pub fn format_usage_reset(resets_at: Option<i64>, now_ms: i64) -> Option<String> {
    usage_view::reset(resets_at, now_ms).map(|text| sentence(&text))
}

/// Formats a limits refresh timestamp (Unix ms) relative to `now_ms`, matching desktop usage view.
#[uniffi::export]
pub fn format_usage_age(fetched_at: i64, now_ms: i64) -> String {
    sentence(&usage_view::age(fetched_at, now_ms))
}

/// Formats a token count with desktop's compact units.
#[uniffi::export]
pub fn format_usage_tokens(count: u64) -> String {
    usage_view::tokens(u128::from(count))
}

#[uniffi::export]
impl MobileClient {
    /// Shares the runtime and chosen SSH host, not the attachment, input or snapshot.
    pub fn session_client(&self) -> Result<Arc<MobileClient>, MobileError> {
        let host = self.host()?;
        let client =
            Self { state: std::sync::Mutex::default(), identity: self.identity.clone(), runtime: self.runtime.clone() };
        client.state.lock().unwrap().host = Some(host);
        Ok(Arc::new(client))
    }

    /// Usage over the last seven days with live limits, as reported by the host.
    pub fn usage(&self) -> Result<UsageSummary, MobileError> {
        self.usage_for_range(MobileUsageRange::Days7, true)
    }

    /// Usage for a chosen rolling range; `refresh_limits: false` returns cached limits immediately.
    pub fn usage_for_range(&self, range: MobileUsageRange, refresh_limits: bool) -> Result<UsageSummary, MobileError> {
        let args = serde_json::to_value(UsageArgs { range: range.into(), refresh_limits, limits_only: false })
            .map_err(failed)?;
        let now = now_ms();
        self.host_answer::<UsageReply>(USAGE, args).map(|reply| summarize(reply, range, now))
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
                            codec: None,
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

        parent.disconnect();
        assert!(parent.session_client().is_err());
        b.prompt("after parent disconnect".into()).unwrap();
        wait("beta still receives prompts", &mut || prompts("beta").len() == 3);
        assert_eq!(prompts("beta")[2], "after parent disconnect");
    }

    #[test]
    fn a_session_client_needs_a_chosen_host() {
        let error = MobileClient::new().unwrap().session_client().err().unwrap();
        assert!(error.to_string().contains("host"));
    }

    #[test]
    fn usage_refreshes_limits_and_supports_cached_reads() {
        let (_rt, _, client) = connected();
        let cached = client.usage_for_range(MobileUsageRange::Hours24, false).unwrap();
        assert_eq!(cached.range, MobileUsageRange::Hours24);
        assert_eq!(cached.series.len(), 25);
        assert_eq!(cached.accounts[0].limits[0].used_percent, Some(25.0));

        let summary = client.usage().unwrap();
        let account = &summary.accounts[0];
        assert_eq!(account.provider, "claude-code");
        assert_eq!(account.account_label.as_deref(), Some("dev@example.com"));
        let row = &account.limits[0];
        assert_eq!(row.label, "Claude Code · 5h");
        assert_eq!(row.used_percent, Some(75.0));
        assert_eq!(row.resets_at, Some(1_797_869_400_000));
    }

    #[test]
    fn usage_becomes_totals_costliest_models_first_and_series_points() {
        let totals = |replies, cost| UsageTotals { replies, input: 10, output: 5, cost, ..Default::default() };
        let reply = UsageReply {
            stats: UsageStats {
                totals: UsageTotals { unpriced_replies: 1, ..totals(3, 1.5) },
                models: vec![
                    UsageModel { provider: "p".into(), model: "p/cheap".into(), totals: totals(2, 0.5) },
                    UsageModel {
                        provider: "p".into(),
                        model: "dear".into(),
                        totals: UsageTotals { unpriced_replies: 1, ..totals(1, 0.0) },
                    },
                    UsageModel { provider: "p".into(), model: "mid".into(), totals: totals(1, 1.0) },
                ],
                ..Default::default()
            },
            limits: Some(LimitsSnapshot { fetched_at: 1_797_853_000_000, accounts: Vec::new() }),
            limits_error: Some("expired".into()),
            host: "box".into(),
        };
        let s = summarize(reply, MobileUsageRange::Days7, 1_797_853_352_000);
        assert_eq!((s.host.as_str(), s.replies, s.cost, s.limits_error.as_str()), ("box", 3, 1.5, "expired"));
        assert_eq!(s.models.iter().map(|m| m.model.as_str()).collect::<Vec<_>>(), ["mid", "p/cheap", "dear"]);
        assert_eq!(s.models[0].total_tokens, 15);
        assert_eq!(s.models[2].cost_text, "—");
        assert_eq!(s.unpriced_note.as_deref(), Some("Total excludes 1 unpriced reply."));
        assert_eq!(s.series.len(), 8);
        assert_eq!(format_usage_age(1_797_853_000_000, 1_797_853_352_000), "Updated 5m ago");
        assert_eq!(format_usage_tokens(1_260_000), "1.3M");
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
