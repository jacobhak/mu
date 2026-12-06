//! The prompt history file: JSON lines, read from the tail and compacted once it has grown.

use std::collections::HashMap;
use std::path::Path;

pub const HISTORY_MAX: usize = 1000;
/// The history file is rewritten down to `HISTORY_MAX` lines once it passes this many.
pub const HISTORY_COMPACT_AT: usize = 4 * HISTORY_MAX;

/// The last `n` non-empty lines of a file, read by seeking back from the end.
pub fn tail_lines(path: &Path, n: usize) -> Vec<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else { return vec![] };
    let Ok(mut pos) = f.seek(SeekFrom::End(0)) else { return vec![] };
    let mut data: Vec<u8> = Vec::new();
    // Need n+1 newlines (or the start of the file) so the first kept line is whole.
    while pos > 0 && data.iter().filter(|b| **b == b'\n').count() <= n {
        let step = pos.min(64 * 1024);
        pos -= step;
        let mut chunk = vec![0u8; step as usize];
        if f.seek(SeekFrom::Start(pos)).is_err() || f.read_exact(&mut chunk).is_err() {
            return vec![];
        }
        chunk.extend_from_slice(&data);
        data = chunk;
    }
    let mut lines: Vec<Vec<u8>> = data.split(|b| *b == b'\n').filter(|l| !l.is_empty()).map(<[u8]>::to_vec).collect();
    if pos > 0 && !lines.is_empty() {
        lines.remove(0); // the first line may be cut at the chunk boundary
    }
    let skip = lines.len().saturating_sub(n);
    lines.drain(..skip);
    lines
}

/// Lines that never go into the history file: `/mcp add` carries env values, headers and urls that
/// can hold tokens.
pub fn withheld(text: &str) -> bool {
    let mut words = text.split_whitespace();
    words.next() == Some("/mcp") && words.next() == Some("add")
}

/// How often each slash command appears in `history`.
pub fn slash_usage(history: &[String]) -> HashMap<String, u32> {
    let mut usage: HashMap<String, u32> = HashMap::new();
    for h in history {
        if let Some(name) = h.split_whitespace().next().and_then(|t| t.strip_prefix('/')) {
            *usage.entry(name.to_owned()).or_default() += 1;
        }
    }
    usage
}

pub fn count_lines(path: &Path) -> usize {
    use std::io::BufRead;
    let Ok(f) = std::fs::File::open(path) else { return 0 };
    let mut r = std::io::BufReader::new(f);
    let (mut n, mut buf) = (0, Vec::new());
    while r.read_until(b'\n', &mut buf).is_ok_and(|k| k > 0) {
        n += 1;
        buf.clear();
    }
    n
}

/// Reads the last `HISTORY_MAX` lines. A file that has grown past `HISTORY_COMPACT_AT` lines is
/// first rewritten, atomically, down to those lines.
pub fn load_history(path: &Path) -> Vec<Vec<u8>> {
    let lines = tail_lines(path, HISTORY_MAX);
    // Counting is only worth doing for a file big enough to plausibly exceed the limit.
    let big = std::fs::metadata(path).is_ok_and(|m| m.len() > (HISTORY_COMPACT_AT as u64) * 40);
    if big && count_lines(path) > HISTORY_COMPACT_AT {
        let mut out = Vec::new();
        for l in &lines {
            out.extend_from_slice(l);
            out.push(b'\n');
        }
        let _ = mu_common::fs::write_atomic(path, &out);
    }
    lines
}

/// The prompts of the history file, oldest first: each line is a JSON string or an object with `text`.
pub fn read(path: Option<&Path>) -> Vec<String> {
    let mut history: Vec<String> = path
        .map(load_history)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|l| match serde_json::from_slice::<serde_json::Value>(&l).ok()? {
            serde_json::Value::String(s) => Some(s),
            serde_json::Value::Object(o) => o.get("text").and_then(|t| t.as_str()).map(String::from),
            _ => None,
        })
        .collect();
    let skip = history.len().saturating_sub(HISTORY_MAX);
    history.drain(..skip);
    history
}
