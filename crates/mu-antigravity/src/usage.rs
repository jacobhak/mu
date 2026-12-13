//! Account quota from `agy usage --json` (Antigravity CLI 1.5.22 and later).
//!
//! The report lists model groups (`Gemini Models`, `Claude and GPT models`), each with a weekly and a
//! five-hour bucket. A bucket without `remaining_fraction` has no data and is left out.

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::path::Path;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

/// `agy usage` asks the account backend, which takes seconds.
const TIMEOUT: Duration = Duration::from_secs(30);

/// Which quota group serves a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    /// Gemini and orchestrator models.
    Gemini,
    /// Claude and GPT models.
    ThirdParty,
}

impl Group {
    /// The group a model's wire id (`gemini-4-neon-low`, `claude-opus-5-5-high`) bills against.
    pub fn of_model(wire_id: &str) -> Self {
        let id = wire_id.to_ascii_lowercase();
        if id.starts_with("claude") || id.starts_with("gpt") { Self::ThirdParty } else { Self::Gemini }
    }

    fn bucket_prefix(self) -> &'static str {
        match self {
            Self::Gemini => "gemini-",
            Self::ThirdParty => "3p-",
        }
    }
}

/// One limit of a group.
#[derive(Debug, Clone, PartialEq)]
pub struct Bucket {
    /// `5h` or `weekly`.
    pub window: String,
    /// Share left, `0.0..=1.0`.
    pub remaining_fraction: f64,
    /// Unix seconds the limit resets at; `None` when the CLI has none (it reports the epoch for an unused
    /// limit).
    pub resets_at: Option<i64>,
}

#[derive(Deserialize)]
struct Report {
    command: Option<ReportCommand>,
}

#[derive(Deserialize)]
struct ReportCommand {
    data: Option<ReportData>,
}

#[derive(Deserialize)]
struct ReportData {
    #[serde(default)]
    groups: Vec<ReportGroup>,
}

#[derive(Deserialize)]
struct ReportGroup {
    #[serde(default)]
    buckets: Vec<ReportBucket>,
}

#[derive(Deserialize)]
struct ReportBucket {
    #[serde(default)]
    id: String,
    #[serde(default)]
    window: String,
    remaining_fraction: Option<f64>,
    reset_time: Option<String>,
}

/// The buckets of `group` in the JSON `agy usage --json` printed.
pub fn parse(json: &str, group: Group) -> Option<Vec<Bucket>> {
    let out: Vec<_> =
        report_buckets(json)?.filter(|b| b.id.starts_with(group.bucket_prefix())).filter_map(to_bucket).collect();
    (!out.is_empty()).then_some(out)
}

fn report_buckets(json: &str) -> Option<impl Iterator<Item = ReportBucket>> {
    let data = serde_json::from_str::<Report>(json).ok()?.command?.data?;
    Some(data.groups.into_iter().flat_map(|g| g.buckets))
}

fn to_bucket(b: ReportBucket) -> Option<Bucket> {
    let remaining_fraction = b.remaining_fraction.filter(|f| f.is_finite())?.clamp(0.0, 1.0);
    let resets_at =
        b.reset_time.and_then(|t| t.parse::<jiff::Timestamp>().ok()).map(|t| t.as_second()).filter(|s| *s > 0);
    Some(Bucket { window: b.window, remaining_fraction, resets_at })
}

/// Runs `<command> usage --json` and returns the buckets of `group`.
pub async fn fetch(command: &Path, group: Group) -> Result<Vec<Bucket>> {
    let body = run(command, false).await?.context("no `agy usage` output")?;
    parse(&body, group).context("`agy usage` reported no quota for the model group")
}

/// Reads quotas for both model groups in one invocation. Returns `None` if the executable is missing.
pub async fn fetch_all(command: &Path) -> Result<Option<Vec<(Group, Bucket)>>> {
    let Some(body) = run(command, true).await? else { return Ok(None) };
    parse_all(&body).map(Some).context("`agy usage` reported no quota")
}

fn parse_all(json: &str) -> Option<Vec<(Group, Bucket)>> {
    let out: Vec<_> = report_buckets(json)?
        .filter_map(|b| {
            let group = [Group::Gemini, Group::ThirdParty].into_iter().find(|g| b.id.starts_with(g.bucket_prefix()))?;
            Some((group, to_bucket(b)?))
        })
        .collect();
    (!out.is_empty()).then_some(out)
}

async fn run(command: &Path, skip_missing: bool) -> Result<Option<String>> {
    let child = Command::new(command)
        .args(["usage", "--json"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn();
    if skip_missing && child.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        return Ok(None);
    }
    let mut child = child.with_context(|| format!("failed to spawn {}", command.display()))?;
    let mut stdout = child.stdout.take().context("no stdout")?;
    let run = async {
        let mut body = String::new();
        stdout.read_to_string(&mut body).await?;
        let status = child.wait().await?;
        anyhow::Ok((status, body))
    };
    let (status, body) =
        tokio::time::timeout(TIMEOUT, run).await.map_err(|_| anyhow::anyhow!("`agy usage` timed out"))??;
    if !status.success() {
        bail!("`agy usage` exited with {status}");
    }
    Ok(Some(body))
}

/// Fraction used, `0.0..=100.0`, for display.
pub fn used_percent(b: &Bucket) -> f64 {
    (1.0 - b.remaining_fraction) * 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = r#"{"conversation_id":"","status":"SUCCESS","response":"","command":{"name":"usage","data":{"groups":[
      {"name":"Gemini Models","buckets":[
        {"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.25,"reset_time":"2026-12-13T16:21:37Z"},
        {"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":1,"reset_time":"2026-12-11T21:59:27Z"}]},
      {"name":"Claude and GPT models","buckets":[
        {"id":"3p-weekly","window":"weekly","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"},
        {"id":"3p-5h","window":"5h","reset_time":"1970-01-01T00:00:00Z"}]}]}}}"#;

    #[test]
    fn a_model_bills_against_its_own_group() {
        assert_eq!(Group::of_model("gemini-4-neon-low"), Group::Gemini);
        assert_eq!(Group::of_model("gemini-pro-orchestrator"), Group::Gemini);
        assert_eq!(Group::of_model("claude-sonnet-5-5-high"), Group::ThirdParty);
        assert_eq!(Group::of_model("gpt-6"), Group::ThirdParty);
    }

    #[test]
    fn parses_one_groups_buckets() {
        let b = parse(REPORT, Group::Gemini).unwrap();
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].window, "weekly");
        assert!((used_percent(&b[0]) - 75.0).abs() < 1e-9);
        assert_eq!(b[0].resets_at, Some(1_797_178_897));
        assert_eq!(b[1].window, "5h");
    }

    #[test]
    fn an_epoch_reset_is_no_reset_and_a_bucket_without_data_is_left_out() {
        let b = parse(REPORT, Group::ThirdParty).unwrap();
        assert_eq!(b.len(), 1, "the 5h bucket has no remaining_fraction");
        assert_eq!(b[0].resets_at, None);
    }

    /// Verbatim `agy usage --json` of 1.5.25.
    #[test]
    fn parses_what_agy_prints() {
        let real = r#"{"conversation_id":"","status":"SUCCESS","response":"Gemini Models\tWeekly Limit Remaining\t1%\t2026-12-13T16:21:37Z\n","duration_seconds":0,"num_turns":0,"usage":{"input_tokens":0,"output_tokens":0,"thinking_tokens":0,"cache_read_tokens":0,"total_tokens":0},"command":{"name":"usage","data":{"description":"Within each group, models share a weekly limit.","groups":[{"name":"Gemini Models","description":"Models within this group: Gemini 4 Neon","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","description":"You have used some of your weekly limit.","window":"weekly","remaining_fraction":0.00843911711126566,"reset_time":"2026-12-13T16:21:37Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":1,"reset_time":"2026-12-11T21:59:27Z"}]},{"name":"Claude and GPT models","description":"Models within this group: Claude Opus 5.5","buckets":[{"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"},{"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}"#;
        let gemini = parse(real, Group::Gemini).unwrap();
        assert!((used_percent(&gemini[0]) - 99.156).abs() < 1e-3);
        let third = parse(real, Group::ThirdParty).unwrap();
        assert_eq!(third.len(), 2);
        assert!(third.iter().all(|b| b.resets_at.is_none() && b.remaining_fraction == 1.0));
    }

    #[test]
    fn garbage_is_no_report() {
        assert!(parse("not json", Group::Gemini).is_none());
        assert!(parse(r#"{"command":{"data":{"groups":[]}}}"#, Group::Gemini).is_none());
    }
}
