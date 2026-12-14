//! Live probes against the real `codex` CLI on PATH (ignored by default).

use mu_codex::{Readiness, probe_readiness, resolve_command, usage};
use std::path::Path;

#[tokio::test]
#[ignore = "requires local codex CLI"]
async fn live_readiness_and_rate_limits() {
    let bin = resolve_command(None, Path::new(".")).expect("codex binary on PATH");
    let ready = probe_readiness(Some(bin.to_str().unwrap()), Path::new("."), true).await;
    match ready {
        Readiness::Ready { version, models, account, .. } => {
            assert!(!version.is_empty());
            assert!(!models.is_empty());
            eprintln!("codex {version}, {} models, account={account:?}", models.len());
        }
        other => panic!("expected Ready, got {other:?}"),
    }
    let report = usage::fetch(&bin).await.expect("usage::fetch");
    eprintln!("rate limits: {report:?}");
    assert!(report.is_some());
}
