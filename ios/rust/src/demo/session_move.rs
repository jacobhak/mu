//! The sample hosts' end of `session_move`: a session's title, directory and files travel as one blob in chunks.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Ended, File, HOME, State, now};

const CHUNK: usize = 512 * 1024;

#[derive(Default)]
pub(super) enum Transfer {
    #[default]
    Empty,
    Sending {
        id: String,
        bytes: Vec<u8>,
        next: usize,
    },
    Receiving {
        id: String,
        bytes: Vec<u8>,
    },
    Installed {
        id: String,
        path: String,
    },
}

#[derive(Serialize, Deserialize)]
struct Bundle {
    title: String,
    first_prompt: String,
    cwd: String,
    files: Vec<(String, String)>,
}

fn id_of(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".jsonl");
    name.rsplit_once('_').map_or(name, |(_, id)| id)
}

pub(super) fn call(st: &mut State, call: &str, args: &Value) -> Option<Result<Value, String>> {
    (call == "session_move").then(|| run(st, args))
}

fn run(st: &mut State, args: &Value) -> Result<Value, String> {
    let op = args["op"].as_str().ok_or("missing move operation")?;
    let id = args["id"].as_str().unwrap_or_default().to_owned();
    let unexpected = || format!("unexpected move operation: {op}");
    let stage = std::mem::take(&mut st.moves);
    let (next, result) = match (op, stage) {
        ("begin", Transfer::Empty) => {
            if st.sessions.iter().any(|s| s.id == id) || st.ended.iter().any(|e| id_of(&e.path) == id) {
                return Err("this host already has that session".into());
            }
            (Transfer::Receiving { id, bytes: Vec::new() }, Ok(json!("demo")))
        }
        ("export", Transfer::Empty) => {
            if st.sessions.iter().any(|s| s.id == id) {
                return Err("the session is still running".into());
            }
            let ended = st.ended.iter().find(|e| id_of(&e.path) == id).ok_or("no such session")?;
            let files = st
                .files
                .iter()
                .filter(|(path, _)| path.starts_with(&format!("{}/", ended.cwd)))
                .map(|(path, file)| (path.clone(), file.text.clone()))
                .collect();
            let bundle = Bundle {
                title: ended.title.clone(),
                first_prompt: ended.first_prompt.clone(),
                cwd: ended.cwd.clone(),
                files,
            };
            let bytes = serde_json::to_vec(&bundle).map_err(|e| e.to_string())?;
            let meta = json!({"chunks": bytes.len().div_ceil(CHUNK), "split": 0, "digest": bytes.len()});
            (Transfer::Sending { id, bytes, next: 0 }, Ok(meta))
        }
        ("read", Transfer::Sending { id, bytes, next }) if args["index"] == next && next * CHUNK < bytes.len() => {
            let chunk = &bytes[next * CHUNK..];
            let data = json!(STANDARD.encode(&chunk[..CHUNK.min(chunk.len())]));
            (Transfer::Sending { id, bytes, next: next + 1 }, Ok(data))
        }
        ("write", Transfer::Receiving { id, mut bytes }) => {
            let data = STANDARD.decode(args["data"].as_str().ok_or("missing chunk")?).map_err(|e| e.to_string())?;
            bytes.extend(data);
            (Transfer::Receiving { id, bytes }, Ok(Value::Null))
        }
        ("install", Transfer::Receiving { id, bytes }) => {
            let bundle: Bundle = serde_json::from_slice(&bytes).map_err(|e| format!("incomplete move: {e}"))?;
            if bundle.title.contains("unmovable") {
                return Err("the destination has no room for this workspace".into());
            }
            if args["meta"]["digest"] != bytes.len() {
                return Err("incomplete move".into());
            }
            for (path, text) in bundle.files {
                st.files.insert(path, File { base: Some(text.clone()), text });
            }
            let path = format!("{HOME}/.mu/sessions/2026-12-21T12-00-00_{id}.jsonl");
            st.ended.push(Ended {
                path: path.clone(),
                title: bundle.title,
                first_prompt: bundle.first_prompt,
                cwd: bundle.cwd.clone(),
                modified: now(),
            });
            (Transfer::Installed { id, path }, Ok(json!(bundle.cwd)))
        }
        ("start", Transfer::Installed { id, path }) => {
            #[cfg(test)]
            if st.ended.iter().any(|e| e.path == path && e.title.starts_with("refuse-start")) {
                st.moves = Transfer::Installed { id, path };
                return Err("launch refused".into());
            }
            st.revive(&path).map_err(|e| e.to_string())?;
            (Transfer::Installed { id, path }, Ok(Value::Null))
        }
        ("verify", Transfer::Installed { id, path }) => {
            if !st.sessions.iter().any(|s| s.id == id) {
                return Err("destination agent not running".into());
            }
            (Transfer::Installed { id, path }, Ok(Value::Null))
        }
        ("rollback", Transfer::Installed { id, path }) => {
            #[cfg(test)]
            if st.ended.iter().any(|e| e.path == path && e.title == "refuse-start-and-rollback") {
                return Err("destination session in use".into());
            }
            st.sessions.retain(|s| s.id != id);
            st.ended.retain(|e| e.path != path);
            (Transfer::Empty, Ok(json!(path)))
        }
        ("archive", Transfer::Sending { id, bytes, next }) if next == bytes.len().div_ceil(CHUNK) => {
            st.ended.retain(|e| id_of(&e.path) != id);
            (Transfer::Empty, Ok(Value::Null))
        }
        _ => return Err(unexpected()),
    };
    st.moves = next;
    result
}
