use base64::{Engine, engine::general_purpose::STANDARD};
use mu_base::message::Usage;
use mu_common::fs::{FileLock, write_private};
use mu_front::host::usage::{UsageRange, UsageStats, UsageStatsBuilder, UsageTotals};
use mu_provider::model::{cost::priced_id, pricing};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, Metadata};
use std::hash::{DefaultHasher, Hasher};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::Path;

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
const RETENTION: i64 = 92 * DAY;
const INDEX_FILE: &str = "stats-v2.json";

fn duration(range: UsageRange) -> i64 {
    match range {
        UsageRange::Hours24 => DAY,
        UsageRange::Days7 => 7 * DAY,
        UsageRange::Days30 => 30 * DAY,
        UsageRange::Days90 => 90 * DAY,
    }
}

/// Includes recorded assistant entries in `[now - range, now]`, including inactive branches.
pub(super) fn refresh_stats(profile_home: &Path, range: UsageRange, now: i64) -> Result<UsageStats, String> {
    refresh(profile_home, range, now, parse_line).map_err(|e| format!("usage stats: {e}"))
}

#[derive(Default, Deserialize, Serialize)]
struct Index {
    pruned_before: i64,
    files: BTreeMap<String, FileIndex>,
}

#[derive(Deserialize, Serialize)]
struct FileIndex {
    stamp: Stamp,
    offset: u64,
    checkpoint: u64,
    hours: BTreeMap<i64, Vec<IndexedModel>>,
}

#[derive(Deserialize, Serialize)]
struct IndexedModel {
    provider: String,
    model: String,
    // Keep exact edges for rolling ranges and retention without rereading sessions.
    timestamps: BTreeMap<i64, UsageTotals>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
struct Stamp {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}

impl From<Metadata> for Stamp {
    fn from(meta: Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
            ctime: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

impl Index {
    fn stats(&self, range: UsageRange, now: i64) -> UsageStats {
        let since = now.saturating_sub(duration(range));
        let span = if range == UsageRange::Hours24 { HOUR } else { DAY };
        let mut stats = UsageStatsBuilder::default();
        for file in self.files.values() {
            for (&hour, models) in file.hours.range(bucket_start(since, HOUR)..=bucket_start(now, HOUR)) {
                for model in models {
                    let mut totals = UsageTotals::default();
                    for (_, &amounts) in model.timestamps.range(since..=now) {
                        totals.accumulate(amounts);
                    }
                    if totals.replies == 0 {
                        continue;
                    }
                    stats.record(&model.provider, &model.model, bucket_start(hour, span), totals);
                }
            }
        }
        stats.finish()
    }
}

impl FileIndex {
    fn record(&mut self, reply: IndexedReply) {
        let models = self.hours.entry(bucket_start(reply.timestamp, HOUR)).or_default();
        let model = match models.iter_mut().find(|m| m.provider == reply.provider && m.model == reply.model) {
            Some(model) => model,
            None => {
                models.push(IndexedModel { provider: reply.provider, model: reply.model, timestamps: BTreeMap::new() });
                models.last_mut().expect("model just inserted")
            }
        };
        model.timestamps.entry(reply.timestamp).or_default().accumulate(reply.totals);
    }

    fn prune(&mut self, cutoff: i64) -> bool {
        let first = bucket_start(cutoff, HOUR);
        let mut changed = self.hours.first_key_value().is_some_and(|(&hour, _)| hour < first);
        if changed {
            self.hours = self.hours.split_off(&first);
        }
        if let Some(models) = self.hours.get_mut(&first) {
            models.retain_mut(|model| {
                if model.timestamps.first_key_value().is_some_and(|(&ts, _)| ts < cutoff) {
                    model.timestamps = model.timestamps.split_off(&cutoff);
                    changed = true;
                }
                !model.timestamps.is_empty()
            });
            if models.is_empty() {
                self.hours.remove(&first);
            }
        }
        changed
    }
}

fn bucket_start(timestamp: i64, span: i64) -> i64 {
    timestamp.saturating_sub(timestamp.rem_euclid(span))
}

fn refresh(
    profile_home: &Path,
    range: UsageRange,
    now: i64,
    mut parse: impl FnMut(&[u8]) -> Option<IndexedReply>,
) -> io::Result<UsageStats> {
    let cache_dir = profile_home.join("usage");
    let _lock = FileLock::exclusive(&cache_dir.join("stats.lock"))?;
    let path = cache_dir.join(INDEX_FILE);
    let cutoff = now.saturating_sub(RETENTION);
    let previous = match fs::read(&path) {
        Ok(data) => serde_json::from_slice::<Index>(&data).ok().filter(|index| index.pruned_before <= cutoff),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let mut dirty = previous.is_none();
    let mut old = previous.unwrap_or_default().files;
    let mut index = Index { pruned_before: cutoff, files: BTreeMap::new() };
    let sessions = profile_home.join("sessions");
    let mut dirs = vec![sessions.clone()];
    while let Some(dir) = dirs.pop() {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        for entry in entries {
            let entry = entry?;
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            let session = entry.path();
            if kind.is_dir() {
                dirs.push(session);
            } else if kind.is_file() && session.extension().is_some_and(|ext| ext == "jsonl") {
                let relative = session.strip_prefix(&sessions).expect("walk rooted at sessions");
                let key = STANDARD.encode(relative.as_os_str().as_encoded_bytes());
                let cached = old.remove(&key);
                match scan(&session, cached, cutoff, &mut parse) {
                    Ok((entry, changed)) => {
                        dirty |= changed;
                        index.files.insert(key, entry);
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => dirty = true,
                    Err(e) => return Err(io::Error::new(e.kind(), format!("{}: {e}", session.display()))),
                }
            }
        }
    }
    if dirty || !old.is_empty() {
        write_private(&path, &serde_json::to_vec(&index)?)?;
    }
    Ok(index.stats(range, now))
}

fn scan(
    session: &Path,
    cached: Option<FileIndex>,
    cutoff: i64,
    parse: &mut impl FnMut(&[u8]) -> Option<IndexedReply>,
) -> io::Result<(FileIndex, bool)> {
    let mut file = File::open(session)?;
    let stamp = Stamp::from(file.metadata()?);
    let cached = cached.filter(|cached| cached.offset <= cached.stamp.len);
    let mut entry = match cached {
        Some(mut cached) if stamp == cached.stamp => {
            let pruned = cached.prune(cutoff);
            return Ok((cached, pruned));
        }
        Some(cached)
            if stamp.len > cached.stamp.len
                && (stamp.dev, stamp.ino) == (cached.stamp.dev, cached.stamp.ino)
                && checkpoint(&file, cached.offset)? == cached.checkpoint =>
        {
            cached
        }
        _ => FileIndex { stamp: stamp.clone(), offset: 0, checkpoint: 0, hours: BTreeMap::new() },
    };
    file.seek(SeekFrom::Start(entry.offset))?;
    let mut reader = BufReader::new((&file).take(stamp.len - entry.offset));
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = reader.read_until(b'\n', &mut line)?;
        if !line.ends_with(b"\n") {
            break;
        }
        entry.offset += n as u64;
        if let Some(reply) = parse(&line).filter(|reply| reply.timestamp >= cutoff) {
            entry.record(reply);
        }
    }
    entry.checkpoint = checkpoint(&file, entry.offset)?;
    entry.stamp = stamp;
    entry.prune(cutoff);
    Ok((entry, true))
}

fn checkpoint(file: &File, offset: u64) -> io::Result<u64> {
    // The title slot can change in place. Sample the header and the end of the parsed prefix
    // to catch truncate-and-regrow without rereading the prefix on every append.
    const TITLE_SLOT: u64 = 256;
    const SAMPLE: u64 = 128;
    let mut hasher = DefaultHasher::new();
    for (start, end) in
        [(TITLE_SLOT.min(offset), (TITLE_SLOT + SAMPLE).min(offset)), (offset.saturating_sub(SAMPLE), offset)]
    {
        let mut buf = [0; SAMPLE as usize];
        let slice = &mut buf[..(end - start) as usize];
        if !slice.is_empty() {
            file.read_exact_at(slice, start)?;
            hasher.write(slice);
        }
    }
    Ok(hasher.finish())
}

#[derive(Deserialize)]
struct Entry {
    #[serde(rename = "type")]
    kind: String,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Message {
    role: String,
    provider: Option<String>,
    model: Option<String>,
    timestamp: Option<i64>,
    usage: Option<Usage>,
}

struct IndexedReply {
    provider: String,
    model: String,
    timestamp: i64,
    totals: UsageTotals,
}

fn parse_line(line: &[u8]) -> Option<IndexedReply> {
    let entry: Entry = serde_json::from_slice(line).ok()?;
    let message = entry.message?;
    if entry.kind != "message" || message.role != "assistant" {
        return None;
    }
    let provider = message.provider?;
    let model = priced_id(&provider, &message.model?);
    let timestamp = message.timestamp?;
    let usage = message.usage.unwrap_or_default();
    let has_tokens = [usage.input, usage.output, usage.cache_read, usage.cache_write, usage.total_tokens]
        .into_iter()
        .any(|n| n != 0);
    let mut cost = usage.cost.total;
    // A recorded zero can mean missing pricing; estimate from the catalogue when tokens were recorded.
    if cost == 0.0
        && has_tokens
        && usage.input.checked_add(usage.cache_read).and_then(|n| n.checked_add(usage.cache_write)).is_some()
    {
        cost = pricing::cost(&model, &usage).map_or(0.0, |price| price.total);
    }
    let cost = if cost.is_finite() { cost } else { 0.0 };
    Some(IndexedReply {
        provider,
        model,
        timestamp,
        totals: UsageTotals {
            replies: 1,
            unpriced_replies: u64::from(has_tokens && cost == 0.0),
            input: usage.input,
            output: usage.output,
            cache_read: usage.cache_read,
            cache_write: usage.cache_write,
            cost,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_front::host::usage::{UsageReply, merge_usage};
    use serde_json::json;
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    const NOW: i64 = 20_000 * DAY + 5 * HOUR + 123;

    fn reply(timestamp: i64, provider: &str, model: &str, cost: f64) -> String {
        let entry = json!({
            "type": "message", "id": "m1", "parentId": null, "timestamp": "2026-01-01T00:00:00Z",
            "message": {
                "role": "assistant", "api": "anthropic-messages", "provider": provider, "model": model,
                "content": [{"type": "text", "text": "not stored in the stats index"}],
                "stopReason": "stop", "timestamp": timestamp,
                "usage": {"input": 7, "output": 5, "cacheRead": 2, "cacheWrite": 1, "cost": {"total": cost}}
            }
        });
        format!("{entry}\n")
    }

    fn put(home: &Path, name: &str, data: impl AsRef<[u8]>) -> PathBuf {
        let path = home.join("sessions").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, data).unwrap();
        path
    }

    fn append(path: &Path, data: &str) {
        OpenOptions::new().append(true).open(path).unwrap().write_all(data.as_bytes()).unwrap();
    }

    fn counted(home: &Path, now: i64) -> (UsageStats, usize) {
        let mut lines = 0;
        let stats = refresh(home, UsageRange::Hours24, now, |line| {
            lines += 1;
            parse_line(line)
        })
        .unwrap();
        (stats, lines)
    }

    #[test]
    fn sessions_and_subagents_with_recorded_and_estimated_cost() {
        let dir = mu_testutil::tmp();
        let home = dir.path();
        let main = concat!(
            "{\"type\":\"title\",\"title\":\"example\"}\n",
            "{\"type\":\"session\",\"id\":\"root\",\"version\":3}\n",
            "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"hello\"}}\n",
            "{\"type\":\"message\",\"message\":{\"role\":\"toolResult\"}}\n",
            "{\"type\":\"compaction\",\"summary\":\"hello\"}\n",
            "not json\n",
        );
        put(
            home,
            "workspace/root.jsonl",
            format!("{main}{}", reply(NOW - HOUR, "anthropic", "claude-sonnet-4-6", 0.25)),
        );
        let child = "{\"type\":\"session\",\"id\":\"child\",\"parentSession\":\"root.jsonl\"}\n";
        let estimate = reply(NOW, "anthropic", "anthropic/claude-sonnet-4-6", 0.0);
        put(home, "workspace/nested/child.jsonl", format!("{child}{estimate}{}", reply(NOW, "test", "unpriced", 0.0)));
        put(home, "workspace/ignore.txt", reply(NOW, "test", "ignored", 3.0));

        let stats = refresh_stats(home, UsageRange::Hours24, NOW).unwrap();
        let usage = Usage { input: 7, output: 5, cache_read: 2, cache_write: 1, ..Usage::default() };
        let priced = pricing::cost("anthropic/claude-sonnet-4-6", &usage).unwrap().total;
        assert!(priced > 0.0);
        assert_eq!(
            stats.totals,
            UsageTotals {
                replies: 3,
                unpriced_replies: 1,
                input: 21,
                output: 15,
                cache_read: 6,
                cache_write: 3,
                cost: 0.25 + priced,
            }
        );
        assert_eq!(stats.cache_hit_rate(), Some(6.0 / 27.0));
        assert_eq!(stats.providers["anthropic"].replies, 2);
        assert_eq!(stats.providers["test"].cost, 0.0);
        assert_eq!(stats.providers["test"].unpriced_replies, 1);
        assert_eq!(counted(home, NOW), (stats.clone(), 0));
        assert_eq!(stats.models.len(), 2);
        assert_eq!(stats.models[0].model, "anthropic/claude-sonnet-4-6");
        assert_eq!(stats.models[0].totals, stats.providers["anthropic"]);
        assert_eq!(
            stats.buckets.iter().map(|b| (b.start, b.totals.replies)).collect::<Vec<_>>(),
            [(bucket_start(NOW - HOUR, HOUR), 1), (bucket_start(NOW, HOUR), 2),]
        );
        let cache_dir = home.join("usage");
        let cache = cache_dir.join(INDEX_FILE);
        assert_eq!(fs::metadata(&cache_dir).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(&cache).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(!fs::read_to_string(cache).unwrap().contains("not stored in the stats index"));
    }

    #[test]
    fn zero_or_missing_cost_needs_tokens_to_count_as_unpriced() {
        let totals = |usage| {
            let entry = json!({
                "type": "message",
                "message": {
                    "role": "assistant", "timestamp": NOW, "provider": "test", "model": "unknown", "usage": usage
                }
            });
            parse_line(entry.to_string().as_bytes()).unwrap().totals
        };
        assert_eq!(totals(json!({"cacheRead": 1})).unpriced_replies, 1);
        assert_eq!(totals(json!({"totalTokens": 1})).unpriced_replies, 1);
        assert_eq!(totals(json!({})).unpriced_replies, 0);
        assert_eq!(totals(json!({"input": 1, "cost": {"total": 0.125}})).unpriced_replies, 0);
    }

    #[test]
    fn reads_totals_from_peers_that_do_not_report_unpriced_replies() {
        let totals: UsageTotals = serde_json::from_value(json!({
            "replies": 2, "input": 10, "output": 5, "cache_read": 0, "cache_write": 0, "cost": 0.25
        }))
        .unwrap();
        assert_eq!(totals.unpriced_replies, 0);
        assert_eq!(totals.cost, 0.25);
    }

    #[test]
    fn only_parses_new_complete_lines() {
        let dir = mu_testutil::tmp();
        let home = dir.path();
        let line = reply(NOW, "test", "model", 0.25);
        let title = |text| {
            let json = format!(r#"{{"type":"title","title":"{text}"}}"#);
            format!("{json:<255}\n")
        };
        let header = r#"{"type":"session","version":3,"id":"root"}"#;
        let path = put(home, "root.jsonl", format!("{}{header}\n{line}", title("original")));
        let (initial, lines) = counted(home, NOW);
        assert_eq!((initial.totals.replies, lines), (1, 3));
        assert_eq!(counted(home, NOW), (initial.clone(), 0));

        OpenOptions::new().write(true).open(&path).unwrap().write_all(title("renamed").as_bytes()).unwrap();
        let partial = line.trim_end();
        append(&path, partial);
        assert_eq!(counted(home, NOW), (initial, 0));
        append(&path, &format!("\nmalformed\n{line}"));
        let (stats, lines) = counted(home, NOW);
        assert_eq!((stats.totals.replies, lines), (3, 3));
        assert_eq!(counted(home, NOW), (stats, 0));
    }

    #[test]
    fn shrink_regrow_replace_and_delete() {
        let dir = mu_testutil::tmp();
        let home = dir.path();
        let first = reply(NOW, "test", "model", 0.25);
        let other = reply(NOW, "test", "model", 0.75);
        let path = put(home, "root.jsonl", first.repeat(3));
        assert_eq!(counted(home, NOW).0.totals.cost, 0.75);

        fs::write(&path, &first).unwrap();
        let (stats, lines) = counted(home, NOW);
        assert_eq!((stats.totals.replies, lines), (1, 1));

        // Same inode, but a rewrite that grew beyond the old EOF.
        fs::write(&path, other.repeat(2)).unwrap();
        let (stats, lines) = counted(home, NOW);
        assert_eq!((stats.totals.cost, lines), (1.5, 2));

        // Same length and identical sampled bytes. An inode change still forces a rescan.
        let replacement = path.with_extension("tmp");
        fs::write(&replacement, other.repeat(2)).unwrap();
        fs::rename(replacement, &path).unwrap();
        let (stats, lines) = counted(home, NOW);
        assert_eq!((stats.totals.cost, lines), (1.5, 2));

        fs::remove_file(path).unwrap();
        assert_eq!(counted(home, NOW), (UsageStats::default(), 0));
        let index: Index = serde_json::from_slice(&fs::read(home.join("usage").join(INDEX_FILE)).unwrap()).unwrap();
        assert!(index.files.is_empty());
    }

    #[test]
    fn rolling_ranges_and_utc_bucket_edges() {
        let dir = mu_testutil::tmp();
        let home = dir.path();
        let mut fixture = String::new();
        for timestamp in [NOW - 90 * DAY, NOW, NOW + 1, NOW - DAY - 1, NOW - DAY, NOW - 7 * DAY, NOW - 30 * DAY] {
            fixture.push_str(&reply(timestamp, "test", "model", 0.25));
        }
        put(home, "root.jsonl", fixture);
        for (range, name, count) in [
            (UsageRange::Hours24, "24h", 2),
            (UsageRange::Days7, "7d", 4),
            (UsageRange::Days30, "30d", 5),
            (UsageRange::Days90, "90d", 6),
        ] {
            assert_eq!(serde_json::to_value(range).unwrap(), name);
            assert_eq!(serde_json::from_value::<UsageRange>(json!(name)).unwrap(), range);
            let stats = refresh_stats(home, range, NOW).unwrap();
            assert_eq!(stats.totals.replies, count);
            let span = if range == UsageRange::Hours24 { HOUR } else { DAY };
            assert_eq!(stats.buckets.last().unwrap().start, bucket_start(NOW, span));
            assert!(stats.buckets.iter().all(|b| b.start.rem_euclid(span) == 0));
            assert!(stats.buckets.windows(2).all(|w| w[0].start < w[1].start));
        }
        let (later, lines) = counted(home, NOW + 1);
        assert_eq!((later.totals.replies, lines), (2, 0));
    }

    #[test]
    fn prunes_at_92_days_without_reparsing() {
        let dir = mu_testutil::tmp();
        let home = dir.path();
        let cutoff = NOW - RETENTION;
        let log: String =
            [cutoff - 1, cutoff, cutoff + 1, NOW].into_iter().map(|ts| reply(ts, "test", "model", 0.25)).collect();
        put(home, "root.jsonl", log);
        let (_, lines) = counted(home, NOW);
        assert_eq!(lines, 4);
        let timestamps = || {
            let index: Index = serde_json::from_slice(&fs::read(home.join("usage").join(INDEX_FILE)).unwrap()).unwrap();
            index
                .files
                .values()
                .flat_map(|f| f.hours.values().flatten())
                .flat_map(|m| m.timestamps.keys().copied())
                .collect::<Vec<_>>()
        };
        assert_eq!(timestamps(), [cutoff, cutoff + 1, NOW]);
        let (_, lines) = counted(home, NOW + 2);
        assert_eq!(lines, 0);
        assert_eq!(timestamps(), [NOW]);
        let (_, lines) = counted(home, NOW);
        assert_eq!(lines, 4);
        assert_eq!(timestamps(), [cutoff, cutoff + 1, NOW]);
    }

    #[test]
    fn merge_sums_breakdowns_and_aligns_bucket_starts() {
        let left = mu_testutil::tmp();
        let right = mu_testutil::tmp();
        let overlapping = reply(NOW, "test", "model", 0.25);
        let unpriced = reply(NOW, "test", "model", 0.0);
        put(left.path(), "left.jsonl", format!("{overlapping}{unpriced}"));
        let earlier = reply(NOW - HOUR, "other", "model", 0.5);
        put(right.path(), "right.jsonl", format!("{overlapping}{earlier}{unpriced}"));

        let merged = merge_usage([left, right].map(|home| UsageReply {
            stats: counted(home.path(), NOW).0,
            limits: None,
            limits_error: None,
            host: String::new(),
        }))
        .stats;
        assert_eq!(merged.totals.replies, 5);
        assert_eq!(merged.totals.unpriced_replies, 2);
        assert_eq!(merged.providers["test"].unpriced_replies, 2);
        assert_eq!(merged.models.iter().map(|m| m.totals.unpriced_replies).collect::<Vec<_>>(), [0, 2]);
        assert_eq!(merged.buckets.iter().map(|b| b.totals.unpriced_replies).collect::<Vec<_>>(), [0, 2]);
        assert_eq!(merged.totals.cost, 1.0);
        assert_eq!(merged.providers["test"].cost, 0.5);
        assert_eq!(merged.models.iter().map(|m| m.totals.replies).collect::<Vec<_>>(), [1, 4]);
        assert_eq!(merged.buckets.iter().map(|b| b.totals.replies).collect::<Vec<_>>(), [1, 4]);
        assert_eq!(merge_usage([]).stats, UsageStats::default());
        assert_eq!(UsageStats::default().cache_hit_rate(), None);
    }
}
