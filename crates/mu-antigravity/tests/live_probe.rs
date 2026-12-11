//! Live integration probes against an installed `antigravity acp` binary.
//!
//! Run explicitly with:
//! `cargo test -p mu-antigravity --test live_probe -- --ignored --nocapture`

use mu_antigravity::usage::{self, Group};
use mu_antigravity::{Readiness, SpawnOpts, complete_once, probe_readiness, resolve_command};
use std::path::PathBuf;
use tokio_util::sync::CancellationToken;

#[tokio::test]
#[ignore = "requires local antigravity CLI and Google OAuth login"]
async fn live_probe_readiness_and_models() {
    let cmd = std::env::var("MU_ANTIGRAVITY_COMMAND").ok();
    let res = probe_readiness(cmd.as_deref(), &std::env::temp_dir(), None, None, true).await;
    match res {
        Readiness::Ready { version, tier, models, .. } => {
            println!("Antigravity ACP {version}, tier={tier:?}, {} models", models.len());
            assert!(!models.is_empty());
        }
        other => panic!("expected Ready, got {other:?}"),
    }
}

#[tokio::test]
#[ignore = "requires local antigravity CLI (1.5.22+) and Google OAuth login"]
async fn live_usage_reports_both_groups() {
    let cmd = std::env::var("MU_ANTIGRAVITY_COMMAND").ok();
    let bin = resolve_command(cmd.as_deref(), &std::env::temp_dir()).expect("antigravity binary");
    for group in [Group::Gemini, Group::ThirdParty] {
        let buckets = usage::fetch(&bin, group).await.expect("agy usage");
        println!("{group:?}: {buckets:?}");
        assert!(!buckets.is_empty());
    }
}

#[tokio::test]
#[ignore = "requires local antigravity CLI and consumes quota"]
async fn live_complete_once_with_system_prompt_append() {
    let cmd = std::env::var("MU_ANTIGRAVITY_COMMAND").ok();
    let bin = resolve_command(cmd.as_deref(), &std::env::temp_dir()).expect("antigravity binary");
    let opts = SpawnOpts::new(bin, PathBuf::from("/tmp"));
    let (text, res) = complete_once(
        opts,
        Some("gemini-3.8-flash"),
        Some("Always include the exact token MU_APPEND_VERIFIED in your reply."),
        "Reply with one short line.",
        CancellationToken::new(),
    )
    .await
    .expect("complete_once");
    println!("reply={text:?}, usage={:?}", res.usage);
    assert!(text.contains("MU_APPEND_VERIFIED"));
}
