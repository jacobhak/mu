use super::*;
use mu_front::limits::{QUOTA_REFRESH, QUOTA_TICK};

#[gpui::test]
fn status_quotas_include_remote_hosts_and_are_read_again(cx: &mut TestAppContext) {
    use mu_base::wire::{AgentLine, WIRE, to_line};
    use mu_common::text::sh_quote;
    use mu_front::host::usage::{AccountLimits, LimitsSnapshot, LimitsSource, UsageLimit, UsageReply, UsageStats};
    use mu_front::host::{HostInfo, encode};

    let account = |provider: &str, used: f64| AccountLimits {
        identity: None,
        source: LimitsSource::Gateway,
        fetched_at: mu_base::message::now_ms(),
        provider: provider.into(),
        account_label: None,
        plan: None,
        limits: vec![UsageLimit {
            id: "5h".into(),
            label: "5h".into(),
            window_id: None,
            window_label: Some("5h".into()),
            duration_ms: None,
            resets_at: None,
            tier: None,
            model_id: None,
            shared: None,
            shared_group: None,
            used_fraction: Some(used),
            status: None,
        }],
    };
    let snapshot = |provider, used| LimitsSnapshot {
        fetched_at: mu_base::message::now_ms(),
        accounts: vec![account(provider, used)],
    };
    let hello = to_line(&AgentLine::Hello {
        wire: WIRE,
        min_wire: None,
        version: "test".into(),
        host: encode(&HostInfo::default()),
        codec: None,
    });
    let reply = |id| {
        to_line(&AgentLine::HostReply {
            id,
            result: Ok(encode(&UsageReply {
                host: "usage-host".into(),
                stats: UsageStats::default(),
                limits: Some(snapshot("openai-codex", 0.75)),
                limits_error: None,
            })),
        })
    };
    let host = format!(
        "read -r hello; printf '%s\\n' {}; read -r cached; printf '%s\\n' {}; read -r fresh; printf '%s\\n' {}",
        sh_quote(&hello),
        sh_quote(&reply(u64::MAX - 1)),
        sh_quote(&reply(u64::MAX - 2)),
    );
    let sources = json!([["/usr/bin/printf", "%s\\n", json!({"remote": "usage-host", "host": host}).to_string()]]);
    let env = Env::new(&format!("[sessions]\nsources = {sources}\n"), model());
    let cache = env.home.join("usage/limits.json");
    std::fs::create_dir_all(env.home.join("usage")).unwrap();
    let write = |used| std::fs::write(&cache, serde_json::to_vec(&snapshot("anthropic", used)).unwrap()).unwrap();
    write(0.25);
    let mut app = App::launch(cx);
    let used = |app: &mut App| {
        app.shell.read_with(&app.vcx, |s, cx| {
            s.quota_accounts(cx).iter().map(|a| (a.provider.clone(), a.limits[0].used_fraction)).collect::<Vec<_>>()
        })
    };
    let both = |local| vec![("anthropic".to_string(), Some(local)), ("openai-codex".to_string(), Some(0.75))];
    app.wait_for("cached local and remote limits", |app| used(app) == both(0.25));
    write(0.5);
    for _ in 0..QUOTA_REFRESH.as_secs() / QUOTA_TICK.as_secs() {
        app.vcx.executor().advance_clock(QUOTA_TICK);
        app.vcx.run_until_parked();
    }
    app.wait_for("the limits read again", |app| used(app) == both(0.5));
    assert!(env.agents().is_empty());
}
