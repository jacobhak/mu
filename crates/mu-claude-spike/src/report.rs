//! Raw logs and the summary: one NDJSON file per session, one `summary.md` per run.
use serde_json::{Value, json};
use std::cell::RefCell;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

/// `<out>/<label>.ndjson`: every message in or out of the claude process, flushed per line.
pub struct Log {
    file: RefCell<std::fs::File>,
    start: Instant,
}

impl Log {
    pub fn create(path: &Path, start: Instant) -> std::io::Result<Self> {
        Ok(Self { file: RefCell::new(std::fs::File::create(path)?), start })
    }

    /// `dir` is `in` (to claude), `out` (from claude) or `note`.
    pub fn write(&self, dir: &str, msg: &Value) {
        let t_ms = self.start.elapsed().as_millis() as u64;
        let line = json!({"t_ms": t_ms, "dir": dir, "msg": msg});
        let mut f = self.file.borrow_mut();
        let _ = writeln!(f, "{line}");
        let _ = f.flush();
    }
}

pub struct UsageRow {
    #[allow(dead_code)]
    pub t_ms: u64,
    pub parent: Option<String>,
    pub input: u64,
    pub cache_read: u64,
    pub cache_creation: u64,
}

/// One row per model request: the `message_start` stream events.
pub fn usage_rows(seen: &[(u64, Value)]) -> Vec<UsageRow> {
    seen.iter()
        .filter(|(_, v)| v["type"] == "stream_event" && v["event"]["type"] == "message_start")
        .map(|(t, v)| {
            let u = &v["event"]["message"]["usage"];
            UsageRow {
                t_ms: *t,
                parent: v["parent_tool_use_id"].as_str().map(String::from),
                input: u["input_tokens"].as_u64().unwrap_or(0),
                cache_read: u["cache_read_input_tokens"].as_u64().unwrap_or(0),
                cache_creation: u["cache_creation_input_tokens"].as_u64().unwrap_or(0),
            }
        })
        .collect()
}

pub fn summary(out: &Path, text: &str) {
    println!("{text}");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(out.join("summary.md")) {
        let _ = writeln!(f, "{text}");
    }
}

/// One `## E<n> …` section: labelled bullets, then CHECK lines.
pub struct Section {
    title: String,
    lines: Vec<String>,
    pub ok: bool,
}

impl Section {
    pub fn new(title: impl Into<String>) -> Self {
        Self { title: title.into(), lines: Vec::new(), ok: true }
    }

    pub fn line(&mut self, text: impl AsRef<str>) {
        self.lines.push(format!("- {}", text.as_ref()));
    }

    pub fn raw(&mut self, text: impl Into<String>) {
        self.lines.push(text.into());
    }

    pub fn check(&mut self, name: &str, pass: bool, detail: impl AsRef<str>) {
        self.ok &= pass;
        self.lines.push(format!("- CHECK {name}: {} ({})", if pass { "PASS" } else { "FAIL" }, detail.as_ref()));
    }

    pub fn finish(self, out: &Path) -> bool {
        summary(out, &format!("\n## {}\n\n{}\n", self.title, self.lines.join("\n")));
        self.ok
    }
}
