//! `/handoff --local`: a brief of a session's recorded work, to start a fresh one with. It is built
//! from the session file alone, so it needs no provider, and it is the same for the same file.
use super::format::visit_chain_messages;
use super::list::id_of;
use anyhow::Result;
use mu_base::message::{Block, Message, is_injected, text_of};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

const REQUEST_BYTES: usize = 4_000;
const REQUESTS_BYTES: usize = 24_000;
const PATHS_BYTES: usize = 8_000;

#[derive(Default)]
struct Calls {
    made: usize,
    ok: usize,
    failed: usize,
}

/// The brief of the session at `path`, or `None` when it records no request.
pub fn brief(path: &Path) -> Result<Option<String>> {
    let mut requests = Vec::new();
    let mut images = 0;
    let mut tools: BTreeMap<String, Calls> = BTreeMap::new();
    let (mut read, mut written) = (BTreeSet::new(), BTreeSet::new());
    let cwd = visit_chain_messages(path, |m| match m {
        Message::User { content, synthetic, command, .. } => {
            let text = text_of(&content);
            if synthetic || is_injected(&text) {
                return;
            }
            images += content.iter().filter(|b| matches!(b, Block::Image(_))).count();
            let text = command.as_deref().unwrap_or(&text).trim();
            if !text.is_empty() {
                requests.push(clip(text));
            }
        }
        Message::Assistant { content, .. } => {
            for b in content {
                let Block::ToolCall { name, arguments, .. } = b else { continue };
                tools.entry(name.clone()).or_default().made += 1;
                let writes =
                    matches!(name.to_ascii_lowercase().as_str(), "write" | "edit" | "multiedit" | "apply_patch");
                named_paths(&arguments, writes, if writes { &mut written } else { &mut read });
            }
        }
        Message::ToolResult { tool_name, is_error, .. } => {
            let calls = tools.entry(tool_name).or_default();
            if is_error {
                calls.failed += 1;
            } else {
                calls.ok += 1;
            }
        }
    })?;
    if requests.is_empty() && images == 0 {
        return Ok(None);
    }

    let mut s = format!(
        "# Handoff brief\n\nContinue the task below in this workspace. This was built from the session record without a \
         model: check the files before relying on it.\n\nWorkspace: {}\nPrevious session: {}\n\n## Requests (oldest first)\n",
        cwd.display(),
        id_of(path)
    );
    let mut budget = REQUESTS_BYTES.saturating_sub(requests.first().map_or(0, String::len));
    let mut from = requests.len();
    while from > 1 && requests[from - 1].len() <= budget {
        from -= 1;
        budget -= requests[from].len();
    }
    for (i, request) in requests.iter().enumerate() {
        if i == 1 && from > 1 {
            let _ = write!(s, "\n[{} earlier requests omitted]\n", from - 1);
        }
        if i == 0 || i >= from {
            let _ = write!(s, "\n### {}\n\n{request}\n", i + 1);
        }
    }
    if images > 0 {
        let _ = write!(s, "\nImages attached to requests: {images} (not included; attach them again if needed).\n");
    }
    if !tools.is_empty() {
        s.push_str("\n## Tool outcomes\n\n");
        for (name, c) in &tools {
            let unknown = c.made.saturating_sub(c.ok + c.failed);
            let _ = write!(s, "- {name}: {} called, {} succeeded, {} failed", c.made, c.ok, c.failed);
            if unknown > 0 {
                let _ = write!(s, ", {unknown} without a result");
            }
            s.push('\n');
        }
    }
    for (title, paths) in [("Paths named by write and edit calls", &written), ("Paths named by other calls", &read)] {
        if paths.is_empty() {
            continue;
        }
        let _ = write!(s, "\n## {title}\n\n");
        let start = s.len();
        for (i, p) in paths.iter().enumerate() {
            if s.len() - start + p.len() + 3 > PATHS_BYTES {
                let _ = writeln!(s, "- and {} more", paths.len() - i);
                break;
            }
            let _ = writeln!(s, "- {p}");
        }
    }
    Ok(Some(s))
}

fn clip(text: &str) -> String {
    if text.len() > REQUEST_BYTES {
        format!("{}\n[cut]", &text[..text.floor_char_boundary(REQUEST_BYTES)])
    } else {
        text.to_string()
    }
}

/// The files and directories a call's arguments name, including an edit payload's headers.
fn named_paths(args: &Value, edit_headers: bool, into: &mut BTreeSet<String>) {
    let mut add = |p: &str| {
        let p = without_selector(p.trim().trim_matches('"'));
        // Session-scoped URLs such as `local://` do not carry over to the next session.
        if !p.is_empty() && !p.contains("://") && !p.contains('\n') {
            into.insert(p.to_string());
        }
    };
    let items = args["items"].as_array().into_iter().flatten();
    for v in std::iter::once(args).chain(items) {
        for key in ["path", "file_path", "cwd"] {
            v[key].as_str().into_iter().for_each(&mut add);
        }
        v["paths"].as_str().into_iter().for_each(&mut add);
        v["paths"].as_array().into_iter().flatten().filter_map(Value::as_str).for_each(&mut add);
    }
    for line in args["input"].as_str().filter(|_| edit_headers).into_iter().flat_map(str::lines) {
        let header = ["@@:open ", "@@:delete ", "*** Update File: ", "*** Add File: ", "*** Delete File: "]
            .iter()
            .find_map(|h| line.strip_prefix(h));
        let hashline = || line.strip_prefix('[')?.strip_suffix(']')?.rsplit_once('#').map(|(path, _)| path);
        header.or_else(hashline).into_iter().for_each(&mut add);
    }
}

/// `path` without a `read` selector such as `:10-20` or `:raw`.
fn without_selector(mut path: &str) -> &str {
    while let Some((head, tail)) = path.rsplit_once(':') {
        let selector = tail == "raw"
            || (tail.starts_with(|c: char| c.is_ascii_digit() || c == '-')
                && tail.chars().all(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | ',')));
        if !selector {
            break;
        }
        path = head;
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    /// A session file holding `messages` as one branch, with a compaction after the first.
    fn session(messages: &[Value]) -> (mu_testutil::TempDir, PathBuf) {
        let dir = mu_testutil::tmp();
        let path = dir.path().join("2026-01-01T00-00-00-000Z_abc.jsonl");
        let mut lines =
            vec![json!({"type":"session","version":3,"id":"abc","timestamp":"t","cwd":"/work"}).to_string()];
        let mut parent = Value::Null;
        for (i, m) in messages.iter().enumerate() {
            let id = format!("m{i}");
            lines.push(json!({"type":"message","id":id,"parentId":parent,"message":m}).to_string());
            parent = json!(id);
            if i == 0 {
                let c = json!({"type":"compaction","id":"c","parentId":parent,"summary":"MODEL SUMMARY",
                    "firstKeptEntryId":"c","tokensBefore":1});
                lines.push(c.to_string());
                parent = json!("c");
            }
        }
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        (dir, path)
    }

    fn user(text: &str) -> Value {
        serde_json::to_value(Message::user(text)).unwrap()
    }

    fn assistant(content: Value) -> Value {
        json!({"role":"assistant","content":content,"api":"a","provider":"p","model":"m",
            "usage":{},"stopReason":"toolUse","timestamp":1})
    }

    fn call(id: &str, name: &str, args: Value) -> Value {
        json!({"type":"toolCall","id":id,"name":name,"arguments":args})
    }

    fn result(id: &str, name: &str, is_error: bool) -> Value {
        json!({"role":"toolResult","toolCallId":id,"toolName":name,"isError":is_error,"timestamp":1,
            "content":[{"type":"text","text":"RAW OUTPUT"}]})
    }

    #[test]
    fn a_brief_has_requests_outcomes_and_paths_but_no_reasoning_or_output() {
        let (_dir, path) = session(&[
            user("Fix the parser"),
            assistant(json!([
                {"type":"thinking","thinking":"SECRET REASONING"},
                {"type":"text","text":"ASSISTANT PROSE"},
                call("1", "read", json!({"path":"src/lex.rs:10-20"})),
                call("2", "edit", json!({"input":"[src/parse.rs#1A2B]\nPUT 1:\n+NEW LINE"})),
                call("3", "edit", json!({"input":"@@:open src/sloppy.rs\n@@:find\nOLD\n@@:rep\nNEW"})),
                call("4", "bash", json!({"command":"cargo test SECRET_COMMAND"})),
                call("5", "grep", json!({"pattern":"x","paths":["src","local://1.log"]})),
            ])),
            result("1", "read", false),
            result("2", "edit", true),
            result("4", "bash", false),
            user("I ran `ls`:\n```\nRAW SHELL OUTPUT\n```"),
            user("<system-notice>RAW BACKGROUND OUTPUT</system-notice>"),
            serde_json::to_value(Message::synthetic_user("JOB NOTICE")).unwrap(),
            user("Also add a test"),
        ]);
        let got = brief(&path).unwrap().unwrap();
        assert_eq!(brief(&path).unwrap().unwrap(), got, "deterministic");
        for want in [
            "Workspace: /work",
            "Previous session: abc",
            "Fix the parser",
            "Also add a test",
            "- edit: 2 called, 0 succeeded, 1 failed, 1 without a result",
            "- read: 1 called, 1 succeeded, 0 failed",
            "## Paths named by write and edit calls\n\n- src/parse.rs\n- src/sloppy.rs\n",
            "## Paths named by other calls\n\n- src\n- src/lex.rs\n",
        ] {
            assert!(got.contains(want), "missing {want:?} in:\n{got}");
        }
        for unwanted in [
            "REASONING",
            "PROSE",
            "RAW OUTPUT",
            "RAW SHELL OUTPUT",
            "RAW BACKGROUND OUTPUT",
            "MODEL SUMMARY",
            "JOB NOTICE",
            "SECRET_COMMAND",
            "NEW LINE",
            "local://",
        ] {
            assert!(!got.contains(unwanted), "{unwanted:?} leaked into:\n{got}");
        }
    }

    #[test]
    fn long_histories_keep_the_first_and_newest_requests() {
        let messages: Vec<Value> = (0..20).map(|i| user(&format!("request {i} {}", "x".repeat(5_000)))).collect();
        let (_dir, path) = session(&messages);
        let got = brief(&path).unwrap().unwrap();
        assert!(got.len() < REQUESTS_BYTES + 1_000, "{}", got.len());
        assert!(got.contains("request 0 ") && got.contains("request 19 ") && got.contains("[cut]"));
        assert!(got.contains("earlier requests omitted") && !got.contains("request 1 "));
    }

    #[test]
    fn a_session_with_no_request_has_no_brief() {
        let (_dir, path) = session(&[assistant(json!([]))]);
        assert_eq!(brief(&path).unwrap(), None);
    }
}
