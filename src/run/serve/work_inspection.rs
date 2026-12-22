use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use mu_base::events::{JobKind, SubagentStatus};
use mu_base::message::{Block, Message, is_injected, text_of};
use mu_front::host::work_inspection::{ChildArgs, ChildRole, ChildRow, ChildTranscript};
use serde::Deserialize;
use serde_json::Value;

const HEADER_BYTES: u64 = 8 << 10;
const SCAN_BYTES: u64 = 512 << 10;
const ROW_BYTES: usize = 4 << 10;
const MAX_ROWS: usize = 48;
const UNAVAILABLE: &str = "The child transcript cannot be read";

pub(super) struct Target {
    path: PathBuf,
    cwd: PathBuf,
    parent: PathBuf,
}

/// The client supplies only the identity of a currently listed child of this agent.
pub(super) fn target(jobs: &[SubagentStatus], parent: Option<&Path>, args: Value) -> Result<Option<Target>, String> {
    let args: ChildArgs = serde_json::from_value(args).map_err(|_| "Expected a job name and start time")?;
    let job = jobs
        .iter()
        .find(|job| {
            job.kind == JobKind::Subagent
                && job.name == args.name
                && ChildArgs::started_ms(job.started) == Some(args.started_ms)
        })
        .ok_or("This subagent is no longer listed")?;
    match (&job.session, parent) {
        (None, _) => Ok(None),
        (Some(path), Some(parent)) => {
            Ok(Some(Target { path: path.clone(), cwd: job.cwd.clone(), parent: parent.into() }))
        }
        _ => Err(UNAVAILABLE.into()),
    }
}

pub(super) fn read(target: Option<Target>) -> Result<Value, String> {
    let transcript = match target {
        Some(target) => read_child(&target, &mu_common::paths::profile_home().join("sessions")).ok_or(UNAVAILABLE)?,
        None => ChildTranscript { available: false, truncated: false, rows: Vec::new() },
    };
    serde_json::to_value(transcript).map_err(|_| UNAVAILABLE.into())
}

fn read_child(target: &Target, sessions: &Path) -> Option<ChildTranscript> {
    let dir = target.path.parent()?.canonicalize().ok()?;
    if !dir.starts_with(sessions.canonicalize().ok()?) || target.path.extension()? != "jsonl" {
        return None;
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(target.path.file_name()?))
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let header = BufReader::new((&mut file).take(HEADER_BYTES))
        .lines()
        .take(2)
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
        .find(|entry| entry["type"] == "session")?;
    if header["parentSession"].as_str().map(Path::new) != Some(target.parent.as_path()) {
        return None;
    }
    let start = meta.len().saturating_sub(SCAN_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.take(SCAN_BYTES).read_to_end(&mut bytes).ok()?;
    let from = if start == 0 { 0 } else { bytes.iter().position(|&b| b == b'\n').map_or(bytes.len(), |i| i + 1) };
    let bytes = &bytes[from..];
    let end = bytes.iter().rposition(|&b| b == b'\n').unwrap_or(0);
    let (rows, clipped) = rows(&bytes[..end], &target.cwd);
    Some(ChildTranscript { available: true, truncated: start != 0 || clipped, rows })
}

/// Follow only the current chain, even if the bounded suffix includes an abandoned branch.
fn rows(bytes: &[u8], cwd: &Path) -> (Vec<ChildRow>, bool) {
    let mut rows = Vec::new();
    let mut cursor = None::<String>;
    let mut first_kept = None::<String>;
    let mut clipped = false;
    for line in bytes.rsplit(|&b| b == b'\n') {
        let Ok(entry) = serde_json::from_slice::<Value>(line) else { continue };
        let Some(id) = entry["id"].as_str().filter(|_| entry["parentId"].is_string() || entry["parentId"].is_null())
        else {
            continue;
        };
        if matches!(entry["type"].as_str(), Some("session" | "title"))
            || cursor.as_deref().is_some_and(|next| next != id)
        {
            continue;
        }
        if entry["type"] == "compaction" && first_kept.is_none() {
            first_kept = entry["firstKeptEntryId"].as_str().map(str::to_owned);
        }
        if entry["type"] == "message"
            && let Ok(message) = Message::deserialize(&entry["message"])
        {
            for (role, text) in visible(message).into_iter().rev() {
                if rows.len() == MAX_ROWS {
                    return finish_rows(rows, true);
                }
                let mut text = mu_base::secrets::redact(&text, cwd).text;
                if text.len() > ROW_BYTES {
                    text.truncate(text.floor_char_boundary(ROW_BYTES));
                    text.push('…');
                    clipped = true;
                }
                rows.push(ChildRow { role, text });
            }
        }
        cursor = entry["parentId"].as_str().map(str::to_owned);
        if cursor.is_none() || first_kept.as_deref() == Some(id) {
            break;
        }
    }
    finish_rows(rows, clipped)
}

fn finish_rows(mut rows: Vec<ChildRow>, clipped: bool) -> (Vec<ChildRow>, bool) {
    rows.reverse();
    (rows, clipped)
}

fn visible(message: Message) -> Vec<(ChildRole, String)> {
    match message {
        Message::User { content, synthetic: false, command, .. } => {
            let text = command.unwrap_or_else(|| text_of(&content));
            if text.trim().is_empty() || is_injected(&text) { Vec::new() } else { vec![(ChildRole::User, text)] }
        }
        Message::Assistant { content, .. } => content
            .into_iter()
            .filter_map(|block| match block {
                Block::Text { text } if !text.trim().is_empty() => Some((ChildRole::Assistant, text)),
                Block::ToolCall { name, .. } => Some((ChildRole::Tool, name)),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::events::SubagentState;
    use serde_json::json;
    use std::time::UNIX_EPOCH;

    #[test]
    fn child_target_requires_listed_job_identity_and_never_takes_a_path() {
        let job = SubagentStatus {
            name: "review".into(),
            agent: "reviewer".into(),
            tools: 0,
            last: String::new(),
            kind: JobKind::Subagent,
            cwd: "/project".into(),
            task: String::new(),
            state: SubagentState::Running,
            started: UNIX_EPOCH,
            ended: None,
            delivered: false,
            note: None,
            session: Some("/child.jsonl".into()),
            model: None,
            ports: vec![],
            call: None,
            result_line: None,
        };
        let jobs = &[job];
        let lookup = |args| target(jobs, Some(Path::new("/parent.jsonl")), args);
        assert_eq!(lookup(json!({"name":"review","started_ms":0})).unwrap().unwrap().path, Path::new("/child.jsonl"));
        assert!(lookup(json!({"name":"review","started_ms":1})).is_err());
        assert!(lookup(json!({"name":"/child.jsonl","started_ms":0})).is_err());
        assert!(lookup(json!({"name":"review","started_ms":0,"path":"/other.jsonl"})).is_err());
    }

    #[test]
    fn child_tail_is_bounded_redacted_and_follows_the_active_chain() {
        let temp = mu_testutil::tmp();
        let dir = temp.path();
        let path = dir.join("child.jsonl");
        let parent = dir.join("parent.jsonl");
        let user =
            |id, from, text: &str| json!({"type":"message","id":id,"parentId":from,"message":Message::user(text)});
        // A synthetic stored key is also redacted in child text, not just in tool output.
        let secret = "fake-child-test-key-57904312597";
        mu_base::secrets::register_stored("child-test", secret);
        let task = user("task", Some("old"), "Inspect the cache.");
        let reply = json!({"type":"message","id":"reply","parentId":"task","message":{
            "role":"assistant","api":"test","provider":"demo","model":"fallback","usage":{},"stopReason":"stop","timestamp":2,
            "content":[{"type":"toolCall","id":"1","name":"read","arguments":{"path":"private tool argument"}},
            {"type":"text","text":format!("Cache uses {secret}")}]}});
        let mut lines = [
            json!({"type":"session","parentSession":parent}),
            user("old", None, &"x".repeat(SCAN_BYTES as usize)),
            task,
            user("abandoned", Some("task"), "abandoned branch"),
            reply,
        ]
        .map(|entry| entry.to_string())
        .join("\n");
        lines.push_str("\n{\"incomplete\":");
        std::fs::write(&path, lines).unwrap();
        let target = Target { path: path.clone(), cwd: dir.into(), parent };
        let transcript = read_child(&target, dir).unwrap();
        assert!(transcript.available && transcript.truncated);
        let shown = transcript.rows.iter().map(|row| row.text.as_str()).collect::<Vec<_>>();
        assert_eq!(&shown[..2], &["Inspect the cache.", "read"]);
        assert_eq!(shown.len(), 3);
        assert!(shown[2].starts_with("Cache uses ") && !shown[2].contains(secret));
        assert!(read_child(&Target { parent: dir.join("wrong.jsonl"), ..target }, dir).is_none());
        let link = dir.join("link.jsonl");
        std::os::unix::fs::symlink(path, &link).unwrap();
        let target = Target { path: link, cwd: dir.into(), parent: dir.join("parent.jsonl") };
        assert!(read_child(&target, dir).is_none());
    }
}
