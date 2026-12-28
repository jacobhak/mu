//! The session file format: entry kinds, the fixed title slot, `load`, which reads a session back along its active
//! chain, and `history_page`, which reads one page of it without loading the rest.
use anyhow::{Context, Result, bail};
use mu_base::events::{AgentEvent, Timing};
use mu_base::message::{Message, Usage};
use mu_base::tool::ToolOutput;
use mu_base::usage_line::{UsageItems, history_extras};
use mu_common::time::iso_ms;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub(super) const TITLE_SLOT_BYTES: usize = 256;

/// The `type` of a session entry. Serialized to the same strings omp uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EntryKind {
    Message,
    Compaction,
    ModelChange,
    ThinkingLevelChange,
    TitleChange,
    ModeChange,
    Custom,
}

impl EntryKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Compaction => "compaction",
            Self::ModelChange => "model_change",
            Self::ThinkingLevelChange => "thinking_level_change",
            Self::TitleChange => "title_change",
            Self::ModeChange => "mode_change",
            Self::Custom => "custom",
        }
    }
}

/// Who chose a session's title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleSource {
    User,
    Auto,
}

impl TitleSource {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Auto => "auto",
        }
    }
}

#[derive(Debug, Clone)]
pub struct CompactionState {
    pub summary: String,
}

#[derive(Debug)]
pub struct StoredUsage {
    pub provider: String,
    pub model: String,
    pub usage: Usage,
}

#[derive(Default)]
pub struct Loaded {
    pub messages: Vec<Message>,
    /// Parallel to `messages`.
    pub entry_ids: Vec<String>,
    /// Usage follows the active chain, including assistant messages outside the compaction window.
    pub usage: Vec<StoredUsage>,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub thinking_source: Option<String>,
    pub compaction: Option<CompactionState>,
    pub title: Option<String>,
    pub mode: Option<(String, Value)>,
    pub plugin_context: BTreeMap<String, String>,
    pub review_base: Option<Value>,
    /// Latest `claude_runtime_v1` checkpoint on the active chain, if any.
    pub claude_runtime: Option<Value>,
    /// Latest `antigravity_runtime_v1` checkpoint on the active chain, if any.
    pub antigravity_runtime: Option<Value>,
    /// Latest `codex_runtime_v1` checkpoint on the active chain, if any.
    pub codex_runtime: Option<Value>,
    /// Where the active branch last worked: its newest `cwd_change`, `None` if it never switched.
    pub cwd: Option<std::path::PathBuf>,
    pub todo: Option<Value>,
    /// The role-selected model chain and its committed position on the active branch.
    pub model_chain: Option<Value>,
    /// The `[experiment] tools` arm a `tool_experiment` entry recorded, e.g. `"shell"`.
    pub tool_arm: Option<String>,
    /// Model IDs with a maximum-context override on the active branch.
    pub max_context_models: HashSet<String>,
    /// Problems found (and repaired) while loading.
    pub warnings: Vec<String>,
}

fn slot_line(title: &str, source: Option<&str>, updated_at: &str, pad: &str) -> String {
    let mut v = json!({"type":"title","v":1,"title":title});
    if let Some(src) = source {
        v["source"] = json!(src);
    }
    v["updatedAt"] = json!(updated_at);
    v["pad"] = json!(pad);
    format!("{v}\n")
}

/// Fixed 256-byte first line, newline included; mirrors omp's `serializeTitleSlot`.
pub(super) fn title_slot(title: &str, source: Option<&str>) -> String {
    let updated_at = iso_ms();
    let cps: Vec<char> = title.chars().collect();
    let (mut lo, mut hi) = (0, cps.len());
    let mut best = String::new();
    while lo <= hi {
        let mid = (lo + hi) / 2;
        let cand: String = cps[..mid].iter().collect();
        if slot_line(&cand, source, &updated_at, "").len() <= TITLE_SLOT_BYTES {
            best = cand;
            lo = mid + 1;
        } else {
            if mid == 0 {
                break;
            }
            hi = mid - 1;
        }
    }
    let pad = TITLE_SLOT_BYTES - slot_line(&best, source, &updated_at, "").len();
    slot_line(&best, source, &updated_at, &" ".repeat(pad))
}

/// What `parse` returns: the loaded session, its last entry's id, and every entry id with its parent.
pub(super) type Parsed = (Loaded, Option<String>, HashMap<String, Option<String>>);

pub(super) fn slot_title(first: &Value) -> Option<String> {
    first["title"].as_str().filter(|t| !t.is_empty()).map(String::from)
}

/// What the first pass keeps per entry: enough to walk the chain and find what to read back.
struct Index {
    id: String,
    parent: Option<String>,
    offset: u64,
    kind: String,
    /// A successful `todo` tool result (it carries the todo list).
    todo: bool,
    /// A `plugin_context` custom entry.
    plugin_ctx: bool,
    /// A `review_base` custom entry.
    review_base: bool,
    /// A `claude_runtime_v1` custom entry.
    claude_runtime: bool,
    /// An `antigravity_runtime_v1` custom entry.
    antigravity_runtime: bool,
    /// A `codex_runtime_v1` custom entry.
    codex_runtime: bool,
    /// A `cwd_change` custom entry.
    cwd_change: bool,
    model_chain: bool,
    tool_arm: bool,
    context_limit: bool,
    transcript_extra: bool,
    usage: Option<Box<StoredUsage>>,
}

impl Index {
    fn is_message(&self) -> bool {
        matches!(self.kind.as_str(), "message" | "custom_message")
    }
}

#[derive(serde::Deserialize)]
struct Probe {
    id: Option<String>,
    #[serde(rename = "parentId")]
    parent_id: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(rename = "customType")]
    custom_type: Option<String>,
    message: Option<ProbeMessage>,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum MaybeUsage {
    Ok(Usage),
    Bad(serde::de::IgnoredAny),
}

#[derive(serde::Deserialize)]
struct ProbeMessage {
    role: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    #[serde(default)]
    usage: Option<MaybeUsage>,
    #[serde(rename = "toolName")]
    tool_name: Option<String>,
    #[serde(rename = "isError")]
    is_error: Option<bool>,
}

#[cfg(test)]
thread_local! {
    /// Bytes this thread read from session files, and the entries it deserialized: what the cost tests count.
    static READ_BYTES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static READ_ENTRIES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn read_at(r: &mut std::io::BufReader<File>, offset: u64) -> Option<Value> {
    use std::io::{BufRead, Seek, SeekFrom};
    r.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = Vec::new();
    r.read_until(b'\n', &mut buf).ok()?;
    #[cfg(test)]
    {
        READ_BYTES.with(|c| c.set(c.get() + buf.len() as u64));
        READ_ENTRIES.with(|c| c.set(c.get() + 1));
    }
    serde_json::from_slice(&buf).ok()
}

/// The first pass over a file: an index of its entries, and the active chain's end. It can be carried on from where
/// it stopped (`read_more`), which is how a page of a growing file is found without reading the file again.
struct Scan {
    title: Option<String>,
    index: Vec<Index>,
    by_id: HashMap<String, usize>,
    /// The last entry written: the leaf of the active chain.
    last: Option<usize>,
    /// 1-based line numbers, with offsets, of lines that did not parse or carry no id.
    damaged: Vec<(usize, u64)>,
    /// Where the next line starts: the end of what was read.
    end: u64,
    line_no: usize,
    header_seen: bool,
    /// The directory in the header.
    cwd: Option<PathBuf>,
    first_seen: bool,
    /// The last line read ended with a newline. One that did not may be a write in progress.
    complete: bool,
}

impl Scan {
    fn new() -> Self {
        Self {
            title: None,
            index: Vec::new(),
            by_id: HashMap::new(),
            last: None,
            damaged: Vec::new(),
            end: 0,
            line_no: 0,
            header_seen: false,
            cwd: None,
            first_seen: false,
            complete: true,
        }
    }

    /// Reads the lines from `self.end` on and adds them to the index.
    fn read_more(&mut self, path: &Path) -> Result<()> {
        use std::io::{BufRead, BufReader, Seek, SeekFrom};
        let file = File::open(path).with_context(|| format!("read {}", path.display()))?;
        let mut reader = BufReader::new(file);
        reader.seek(SeekFrom::Start(self.end))?;
        let mut offset = self.end;
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let start = offset;
            let n = reader.read_until(b'\n', &mut buf).with_context(|| format!("read {}", path.display()))?;
            if n == 0 {
                break;
            }
            #[cfg(test)]
            READ_BYTES.with(|c| c.set(c.get() + n as u64));
            offset += n as u64;
            self.line_no += 1;
            self.complete = buf.ends_with(b"\n");
            if buf.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            if !self.header_seen {
                let v: Option<Value> = serde_json::from_slice(&buf).ok();
                if !self.first_seen && v.as_ref().is_some_and(|v| v["type"] == "title") {
                    self.first_seen = true;
                    self.title = v.as_ref().and_then(slot_title);
                    continue;
                }
                // A title slot torn by a crash: full size, not JSON. The file goes on without a title.
                if !self.first_seen && v.is_none() && n == TITLE_SLOT_BYTES {
                    self.first_seen = true;
                    continue;
                }
                let Some(header) = v.filter(|h| h["type"] == "session" && h["version"] == 3) else {
                    bail!("not a v3 session file: {}", path.display());
                };
                self.cwd = header["cwd"].as_str().filter(|c| !c.is_empty()).map(PathBuf::from);
                self.header_seen = true;
                continue;
            }
            let Some(p) = serde_json::from_slice::<Probe>(&buf).ok().filter(|p| p.id.is_some()) else {
                self.damaged.push((self.line_no, start));
                continue;
            };
            let Some(id) = p.id else { continue };
            let kind = p.kind.unwrap_or_default();
            let todo = kind == "message"
                && p.message
                    .as_ref()
                    .is_some_and(|m| m.tool_name.as_deref() == Some("todo") && m.is_error == Some(false));
            let usage = if kind == "message" {
                p.message.and_then(|m| match (m.role.as_deref(), m.usage) {
                    (Some("assistant"), Some(MaybeUsage::Ok(usage))) => Some(Box::new(StoredUsage {
                        provider: m.provider.unwrap_or_default(),
                        model: m.model.unwrap_or_default(),
                        usage,
                    })),
                    _ => None,
                })
            } else {
                None
            };
            let custom = |name: &str| kind == "custom" && p.custom_type.as_deref() == Some(name);
            let (plugin_ctx, review_base) = (custom("plugin_context"), custom("review_base"));
            let (claude_runtime, antigravity_runtime, codex_runtime) =
                (custom("claude_runtime_v1"), custom("antigravity_runtime_v1"), custom("codex_runtime_v1"));
            let (cwd_change, model_chain) = (custom(super::file::CWD_CHANGE), custom("model_chain"));
            let tool_arm = custom(super::file::TOOL_ARM);
            let context_limit = custom(super::file::CONTEXT_LIMIT);
            let transcript_extra = custom("muTiming") || custom("muTurnError") || custom("muRequestNote");
            self.by_id.insert(id.clone(), self.index.len());
            self.last = Some(self.index.len());
            self.index.push(Index {
                id,
                parent: p.parent_id,
                offset: start,
                kind,
                todo,
                plugin_ctx,
                review_base,
                claude_runtime,
                antigravity_runtime,
                codex_runtime,
                cwd_change,
                model_chain,
                tool_arm,
                context_limit,
                transcript_extra,
                usage,
            });
        }
        self.end = offset;
        if !self.header_seen {
            bail!("not a v3 session file: {}", path.display());
        }
        Ok(())
    }

    /// How many bytes the line of entry `i` takes (the lines up to the next entry's, or the end of what was read).
    fn line_bytes(&self, i: usize) -> usize {
        let next = self.index.get(i + 1).map_or(self.end, |e| e.offset);
        next.saturating_sub(self.index[i].offset) as usize
    }

    /// Whether the last entry indexed is still where it was: a file rewritten in place under the index shows here.
    fn last_entry_intact(&self, path: &Path) -> bool {
        let Some(last) = self.index.last() else { return true };
        let Ok(file) = File::open(path) else { return false };
        read_at(&mut std::io::BufReader::new(file), last.offset).is_some_and(|v| v["id"].as_str() == Some(&last.id))
    }
    /// Positions in `index` of the active chain, root first.
    fn chain(&self) -> Vec<usize> {
        let mut chain: Vec<usize> = Vec::new();
        let mut cur = self.last;
        while let Some(i) = cur {
            chain.push(i);
            cur = self.index[i].parent.as_deref().and_then(|p| self.by_id.get(p).copied());
            if chain.len() > self.index.len() {
                break;
            }
        }
        chain.reverse();
        chain
    }

    /// A warning when the walk from the leaf ended at a parent that is not indexed: the entries
    /// before it are cut off. Names the last damaged line before the chain's first entry.
    fn cut_warning(&self, chain: &[usize]) -> Option<String> {
        let root = &self.index[*chain.first()?];
        let parent = root.parent.as_deref()?;
        let unreachable = self.index.iter().filter(|e| e.offset < root.offset).count();
        let cause = match self.damaged.iter().rev().find(|(_, off)| *off < root.offset) {
            Some((line, _)) => format!("line {line} is damaged"),
            None => format!("parent {parent} of entry {} is missing", root.id),
        };
        Some(format!("{unreachable} earlier entries are unreachable ({cause})"))
    }
}

pub(super) struct ChainLine {
    pub id: String,
    pub parent: Option<String>,
    pub offset: u64,
    pub context_limit: bool,
}

/// The active chain, root first: what a fork copies.
pub(super) fn chain_lines(path: &Path) -> Result<Vec<ChainLine>> {
    let s = scan(path)?;
    Ok(s.chain()
        .into_iter()
        .map(|i| {
            let e = &s.index[i];
            ChainLine { id: e.id.clone(), parent: e.parent.clone(), offset: e.offset, context_limit: e.context_limit }
        })
        .collect())
}

/// Visits the active branch, including messages a compaction summarized away, returning its last working directory.
pub(super) fn visit_chain_messages(path: &Path, mut visit: impl FnMut(Message)) -> Result<PathBuf> {
    let scan = scan(path)?;
    let mut rd = std::io::BufReader::new(File::open(path)?);
    let chain = scan.chain();
    let dirs = work_dirs(&mut rd, &scan, &chain);
    for i in chain.into_iter().filter(|&i| scan.index[i].kind == "message") {
        if let Some(mut v) = read_at(&mut rd, scan.index[i].offset)
            && let Some(message) = v.get_mut("message")
            && let Ok(mut m) = serde_json::from_value::<Message>(message.take())
        {
            if matches!(m, Message::User { .. }) {
                redact_messages(std::slice::from_mut(&mut m), &dirs);
            }
            visit(m);
        }
    }
    Ok(dirs.into_iter().last().unwrap_or_default())
}

/// Reads line by line and keeps only an index.
fn scan(path: &Path) -> Result<Scan> {
    let mut scan = Scan::new();
    scan.read_more(path)?;
    Ok(scan)
}

/// Where the window of messages a session loads begins, as a position in `chain`: entries before the latest
/// compaction's first kept entry are summarized away. With the compaction entry that says so, if there is one.
fn compaction_window(index: &[Index], chain: &[usize], rd: &mut std::io::BufReader<File>) -> (usize, Option<Value>) {
    let Some(c) = chain.iter().rposition(|&i| index[i].kind == "compaction") else { return (0, None) };
    let v = read_at(rd, index[chain[c]].offset).unwrap_or(Value::Null);
    let kept = v["firstKeptEntryId"].as_str();
    let start = chain[..c].iter().position(|&i| Some(index[i].id.as_str()) == kept).unwrap_or(c);
    (start, Some(v))
}

/// How many session files keep an index between page reads.
const INDEXED_FILES: usize = 8;

/// The indexes of the files `history_page` has read, least recently used first. An index holds ids and line
/// offsets, never messages. It stays right while the file only grows: a session file is append-only except for its
/// title slot, which is rewritten in place at the same size. A shorter file, a last entry that is no longer where
/// the index put it, or a tail that did not end its line (a write in progress) read the file afresh.
static INDEXES: Mutex<Vec<(PathBuf, Arc<Mutex<Scan>>)>> = Mutex::new(Vec::new());

/// `f` over the index of `path`, brought up to what the file holds now.
fn with_index<T>(path: &Path, f: impl FnOnce(&Scan) -> Result<T>) -> Result<T> {
    let handle = {
        let mut all = INDEXES.lock().unwrap_or_else(|e| e.into_inner());
        match all.iter().position(|(p, _)| p == path) {
            Some(i) => {
                let entry = all.remove(i);
                let handle = entry.1.clone();
                all.push(entry);
                handle
            }
            None => {
                if all.len() >= INDEXED_FILES {
                    all.remove(0);
                }
                let handle = Arc::new(Mutex::new(Scan::new()));
                all.push((path.to_path_buf(), handle.clone()));
                handle
            }
        }
    };
    let mut scan = handle.lock().unwrap_or_else(|e| e.into_inner());
    let len = std::fs::metadata(path).with_context(|| format!("read {}", path.display()))?.len();
    if scan.header_seen && scan.complete && len >= scan.end && scan.last_entry_intact(path) {
        if len > scan.end {
            scan.read_more(path)?;
        }
    } else {
        *scan = Scan::new();
        scan.read_more(path)?;
    }
    f(&scan)
}

/// The least a chunk of messages a page is cut from reaches back, in bytes of the file.
const PAGE_CHUNK_MIN: usize = 64 * 1024;

/// One page of a session's stored history, without loading the rest: the events of the messages up to and including
/// the entry `upto` (the end of the conversation for `None`), reaching back about `budget` bytes (`size` says how many
/// bytes events come to) and on to the start of the turn it stopped in, and the entry the conversation before the
/// page ends at. It is what `mu_base::message::history_page` gives over `load`'s messages, read from the entries
/// that make the page: the file is indexed once (`INDEXES`), and a page deserializes only the lines it needs.
pub fn history_page(
    path: &Path,
    upto: Option<&str>,
    budget: usize,
    size: impl Fn(&[AgentEvent]) -> usize,
    usage: UsageItems,
) -> Result<(Vec<AgentEvent>, Option<String>)> {
    read_page(path, upto, budget, size, false, false, usage)
}

/// The same page as `history_page`, with completed timings and turn errors from the stored active chain.
pub fn timed_history_page(
    path: &Path,
    upto: Option<&str>,
    budget: usize,
    size: impl Fn(&[AgentEvent]) -> usize,
    usage: UsageItems,
) -> Result<(Vec<AgentEvent>, Option<String>)> {
    read_page(path, upto, budget, size, true, false, usage)
}

/// Budget by conversation and leave a reference to the stored entry in place of each tool result.
pub fn compact_history_page(
    path: &Path,
    upto: Option<&str>,
    budget: usize,
    timings: bool,
    usage: UsageItems,
) -> Result<(Vec<AgentEvent>, Option<String>)> {
    read_page(path, upto, budget, mu_base::wire::conversation_size, timings, true, usage)
}

/// The result of the tool call `call` that the entry `entry` stores, `None` if it stores no such result.
pub fn stored_tool_result(path: &Path, entry: &str, call: &str) -> Result<Option<ToolOutput>> {
    with_index(path, |scan| {
        let Some(&i) = scan.by_id.get(entry) else { return Ok(None) };
        let mut rd = std::io::BufReader::new(File::open(path)?);
        let dirs = work_dirs(&mut rd, scan, &scan.chain());
        let (mut messages, _) = read_messages(&mut rd, &scan.index, &[i]);
        redact_messages(&mut messages, &dirs);
        Ok(mu_base::message::history_events(&messages).into_iter().find_map(|e| match e {
            AgentEvent::ToolEnd { id, output, .. } if id == call => Some(output),
            _ => None,
        }))
    })
}

fn page_end(index: &[Index], chain: &[usize], id: &str, timings: bool) -> usize {
    let Some(p) = chain.iter().position(|&i| index[i].id == id) else { return 0 };
    if timings && index[chain[p]].is_message() {
        // A message cursor also includes timings before the next message.
        chain[p + 1..].iter().position(|&i| index[i].is_message()).map_or(chain.len(), |n| p + 1 + n)
    } else {
        p + 1
    }
}

fn read_page(
    path: &Path,
    upto: Option<&str>,
    budget: usize,
    size: impl Fn(&[AgentEvent]) -> usize,
    timings: bool,
    compact: bool,
    usage: UsageItems,
) -> Result<(Vec<AgentEvent>, Option<String>)> {
    with_index(path, |scan| {
        let chain = scan.chain();
        let mut rd = std::io::BufReader::new(File::open(path)?);
        let dirs = work_dirs(&mut rd, scan, &chain);
        let (start, _) = compaction_window(&scan.index, &chain, &mut rd);
        // The active turn can start just after a non-message entry, such as a model change.
        let chain = &chain[start..];
        let through = upto.map_or(chain.len(), |id| page_end(&scan.index, chain, id, timings));
        let held: Vec<usize> = chain[..through].iter().copied().filter(|&i| scan.index[i].is_message()).collect();
        let end = held.len();
        // Bytes of the file stand in for the page's size until the messages are read; a chunk that does not reach
        // back to the start of a turn is read again, longer.
        let mut want = budget.max(PAGE_CHUNK_MIN).saturating_mul(2);
        loop {
            let (mut lo, mut bytes) = (end, 0usize);
            while lo > 0 && bytes < want {
                lo -= 1;
                bytes += scan.line_bytes(held[lo]);
            }
            let (mut messages, mut ids) = read_messages(&mut rd, &scan.index, &held[lo..end]);
            redact_messages(&mut messages, &dirs);
            mu_base::message::repair_tool_pairs_with_ids(&mut messages, Some(&mut ids));
            let from = mu_base::message::page_back(&messages, messages.len(), budget, &size);
            // The page starts inside the chunk, so it starts at a turn the chunk holds whole.
            if lo == 0 || from > 0 {
                let earlier = mu_base::message::entry_before(&ids, from);
                let (messages, ids) = (&messages[from..], &ids[from..]);
                let mut extras = if timings {
                    let begin = earlier.as_deref().map_or(0, |id| page_end(&scan.index, chain, id, true));
                    read_transcript_extras(&mut rd, &scan.index, &chain[begin..through], messages, ids)
                } else {
                    Vec::new()
                };
                extras.extend(history_extras(messages, usage));
                extras.sort_by_key(|(after, _)| *after);
                let mut events = mu_base::message::events_of(messages, Some((ids, earlier.as_deref())), extras);
                if compact {
                    // Call ids may repeat. Pair in message order, leaving synthetic results without an entry intact.
                    let entries = messages.iter().zip(ids).filter(|(m, _)| matches!(m, Message::ToolResult { .. }));
                    let ends = events.iter_mut().filter(|e| matches!(e, AgentEvent::ToolEnd { .. }));
                    for (event, (_, entry)) in ends.zip(entries) {
                        if !entry.is_empty() {
                            mu_base::wire::compact_tools(std::slice::from_mut(event), |_, _| entry.clone());
                        }
                    }
                }
                return Ok((events, earlier));
            }
            want = want.saturating_mul(2);
        }
    })
}

/// The directories a session's stored secrets may come from: the one it started in and the one it last worked in.
fn work_dirs(rd: &mut std::io::BufReader<File>, scan: &Scan, chain: &[usize]) -> Vec<PathBuf> {
    let last = chain
        .iter()
        .rev()
        .find(|&&i| scan.index[i].cwd_change)
        .and_then(|&i| read_at(rd, scan.index[i].offset))
        .and_then(|v| v["data"]["cwd"].as_str().filter(|c| !c.is_empty()).map(PathBuf::from));
    scan.cwd.iter().cloned().chain(last).collect()
}

/// What resuming redacts, for every reader of stored history: sessions written before redaction, or with it off,
/// may hold secrets.
pub fn redact_messages(messages: &mut [Message], dirs: &[PathBuf]) {
    // With no directory known, what is known process-wide still applies.
    let none = [PathBuf::new()];
    let dirs = if dirs.is_empty() { &none[..] } else { dirs };
    for m in messages {
        for dir in dirs {
            mu_base::message::redact_message(m, dir);
        }
    }
}

fn read_transcript_extras(
    rd: &mut std::io::BufReader<File>,
    index: &[Index],
    chain: &[usize],
    messages: &[Message],
    ids: &[String],
) -> Vec<(usize, AgentEvent)> {
    let mut anchors = ids.iter().enumerate().filter(|(_, id)| !id.is_empty()).peekable();
    let (mut after, mut result, mut extras) = (0, None, Vec::new());
    for &i in chain {
        let e = &index[i];
        if e.is_message() {
            result = None;
            if let Some((at, id)) = anchors.peek()
                && *id == &e.id
            {
                after = *at + 1;
                if let Message::ToolResult { tool_call_id, .. } = &messages[*at] {
                    result = Some(tool_call_id);
                }
                anchors.next();
            }
        }
        if !e.transcript_extra {
            continue;
        }
        let Some(v) = read_at(rd, e.offset) else { continue };
        if v["customType"] == "muTurnError" {
            if let Some(message) = v["data"].as_str() {
                extras.push((after, AgentEvent::Error(message.to_owned())));
            }
        } else if v["customType"] == "muRequestNote" {
            if let Some(note) = v["data"].as_str() {
                extras.push((after, AgentEvent::Notice(note.to_owned())));
            }
        } else if let Ok(timing) = serde_json::from_value::<Timing>(v["data"].clone()) {
            // Tool IDs can repeat; the preceding result identifies the call.
            let completed = match &timing {
                Timing::Tool { id, duration_ms, .. } => duration_ms.is_some() && result == Some(id),
                Timing::Turn { duration_ms, .. } => duration_ms.is_some(),
                Timing::Job { .. } => true,
            };
            if completed {
                extras.push((after, AgentEvent::Timing(timing)));
            }
        }
    }
    // Keep tool timing adjacent to its ToolEnd, even if a standalone timing was recorded in the same gap.
    extras.sort_by_key(|(after, event)| (*after, !matches!(event, AgentEvent::Timing(Timing::Tool { .. }))));
    extras
}

/// The messages of the entries `at`, as `parse` loads them: a `system` message and one that does not parse are
/// left out, a `custom_message` is a reminder to the model.
fn read_messages(rd: &mut std::io::BufReader<File>, index: &[Index], at: &[usize]) -> (Vec<Message>, Vec<String>) {
    let (mut messages, mut ids) = (Vec::new(), Vec::new());
    for &i in at {
        let e = &index[i];
        let Some(v) = read_at(rd, e.offset) else { continue };
        if e.kind == "message" {
            if v["message"]["role"] == "system" {
                continue;
            }
            let Ok(m) = serde_json::from_value::<Message>(v["message"].clone()) else { continue };
            messages.push(m);
        } else {
            let text = match &v["content"] {
                Value::String(s) => s.clone(),
                Value::Array(a) => a.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
                _ => continue,
            };
            messages.push(Message::user(&format!("<system-reminder>\n{text}\n</system-reminder>")));
        }
        ids.push(e.id.clone());
    }
    (messages, ids)
}

/// Two passes over the file. The first (`scan`) keeps only an index; the second deserializes just
/// the entries that matter: everything from the latest compaction's first kept entry onwards,
/// plus the small state entries (model, title, mode, plugin context, latest todo). Peak memory
/// follows the active chain, not the file.
pub(super) fn parse(path: &Path) -> Result<Parsed> {
    use std::io::BufReader;
    let scan = scan(path)?;
    let chain = scan.chain();
    let cut = scan.cut_warning(&chain);
    let Scan { title, mut index, .. } = scan;
    let mut rd = BufReader::new(File::open(path)?);
    let mut loaded = Loaded { title, ..Default::default() };
    loaded.warnings.extend(cut);
    let (start, compaction) = compaction_window(&index, &chain, &mut rd);
    if let Some(v) = compaction {
        loaded.compaction = Some(CompactionState { summary: v["summary"].as_str().unwrap_or_default().into() });
    }
    let last_todo = chain.iter().rposition(|&i| index[i].todo);
    for (pos, &i) in chain.iter().enumerate() {
        let e = &mut index[i];
        if let Some(usage) = e.usage.take() {
            loaded.usage.push(*usage);
        }
        let in_window = pos >= start;
        let needed = match e.kind.as_str() {
            "message" => in_window || last_todo == Some(pos),
            "custom_message" => in_window,
            "model_change" | "thinking_level_change" | "title_change" | "mode_change" => true,
            "custom" => {
                e.plugin_ctx
                    || e.review_base
                    || e.claude_runtime
                    || e.antigravity_runtime
                    || e.codex_runtime
                    || e.cwd_change
                    || e.model_chain
                    || e.tool_arm
                    || e.context_limit
            }
            _ => false,
        };
        if !needed {
            continue;
        }
        let Some(mut v) = read_at(&mut rd, e.offset) else { continue };
        let id = || e.id.clone();
        match e.kind.as_str() {
            "message" => {
                // pi records its system prompt and tool list as a `system` message; mu builds its own.
                if v["message"]["role"] == "system" {
                    continue;
                }
                let message = v.get_mut("message").map(Value::take).unwrap_or_default();
                let Ok(m) = serde_json::from_value::<Message>(message) else {
                    loaded.warnings.push(format!("skipped unparseable message entry {}", e.id));
                    continue;
                };
                if last_todo == Some(pos)
                    && let Message::ToolResult { details: Some(d), .. } = &m
                    && d.get("phases").is_some()
                {
                    loaded.todo = Some(d["phases"].clone());
                }
                if in_window {
                    loaded.entry_ids.push(id());
                    loaded.messages.push(m);
                }
            }
            "custom_message" => {
                let text = match v.get_mut("content").map(Value::take) {
                    Some(Value::String(s)) => s,
                    Some(Value::Array(a)) => a.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
                    _ => continue,
                };
                loaded.entry_ids.push(id());
                loaded.messages.push(Message::user(&format!("<system-reminder>\n{text}\n</system-reminder>")));
            }
            "model_change" => {
                loaded.model_chain = None;
                // omp writes `model: "provider/id"`; pi writes `provider` and `modelId`.
                loaded.model = match (v["provider"].as_str(), v["modelId"].as_str()) {
                    (Some(p), Some(m)) => Some(format!("{p}/{m}")),
                    _ => v["model"].as_str().map(String::from),
                };
            }
            "thinking_level_change" => {
                loaded.thinking = v["thinkingLevel"].as_str().map(String::from);
                loaded.thinking_source = v["source"].as_str().map(String::from);
            }
            "title_change" => loaded.title = v["title"].as_str().filter(|t| !t.is_empty()).map(String::from),
            "mode_change" => {
                let data = v.get_mut("data").map(Value::take).unwrap_or_default();
                loaded.mode = Some((v["mode"].as_str().unwrap_or("none").into(), data));
            }
            "custom" => {
                let data = v.get_mut("data").map(Value::take).unwrap_or_default();
                if e.model_chain {
                    if let Some(model) = data["committed_model"].as_str() {
                        loaded.model = Some(model.to_string());
                    }
                    loaded.model_chain = Some(data);
                } else if e.review_base {
                    loaded.review_base = Some(data);
                } else if e.claude_runtime {
                    loaded.claude_runtime = Some(data);
                } else if e.antigravity_runtime {
                    loaded.antigravity_runtime = Some(data);
                } else if e.codex_runtime {
                    loaded.codex_runtime = Some(data);
                } else if e.tool_arm {
                    loaded.tool_arm = data["arm"].as_str().map(String::from);
                } else if e.context_limit {
                    if let Some(model) = data["model"].as_str() {
                        if data["max"] == true {
                            loaded.max_context_models.insert(model.into());
                        } else {
                            loaded.max_context_models.remove(model);
                        }
                    }
                } else if e.cwd_change {
                    loaded.cwd = data["cwd"].as_str().filter(|c| !c.is_empty()).map(std::path::PathBuf::from);
                } else if let (Some(p), Some(c)) = (data["plugin"].as_str(), data["context"].as_str()) {
                    loaded.plugin_context.insert(p.into(), c.into());
                }
            }
            _ => {}
        }
    }
    loaded.plugin_context.retain(|_, c| !c.is_empty());
    let notes = mu_base::message::repair_tool_pairs_with_ids(&mut loaded.messages, Some(&mut loaded.entry_ids));
    loaded.warnings.extend(notes);
    let parents = index.iter().map(|e| (e.id.clone(), e.parent.clone())).collect();
    Ok((loaded, index.last().map(|e| e.id.clone()), parents))
}

pub fn load(path: &Path) -> Result<Loaded> {
    Ok(parse(path)?.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mu-test-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_tool_experiment_entry_loads_its_arm() {
        let d = tmp("tool-arm");
        let p = d.join("s.jsonl");
        let header = json!({"type":"session","version":3,"id":"a","timestamp":"t","cwd":"/"});
        let arm =
            json!({"type":"custom","id":"1","parentId":null,"customType":"tool_experiment","data":{"arm":"shell"}});
        std::fs::write(&p, format!("{header}\n{arm}\n")).unwrap();
        assert_eq!(load(&p).unwrap().tool_arm.as_deref(), Some("shell"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn model_chain_tracks_the_active_branch_even_before_compaction() {
        let d = tmp("model-chain");
        let p = d.join("s.jsonl");
        let header = json!({"type":"session","version":3,"id":"a","timestamp":"t","cwd":"/"});
        let first = json!({"type":"custom","id":"1","parentId":null,"customType":"model_chain","data":{"models":["a/one","a/two"],"index":0}});
        let abandoned = json!({"type":"custom","id":"2","parentId":"1","customType":"model_chain","data":{"models":["a/one","a/two"],"index":1}});
        let active = json!({"type":"custom","id":"3","parentId":"1","customType":"rewind","data":{}});
        std::fs::write(&p, format!("{header}\n{first}\n{abandoned}\n{active}\n")).unwrap();
        assert_eq!(load(&p).unwrap().model_chain, Some(first["data"].clone()));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn model_change_clears_old_chain_and_later_chain_records_progress() {
        let d = tmp("model-chain-switch");
        let p = d.join("s.jsonl");
        let header = json!({"type":"session","version":3,"id":"a","timestamp":"t","cwd":"/"});
        let first = json!({"type":"custom","id":"1","parentId":null,"customType":"model_chain","data":{"models":["a/one","a/two"],"index":1,"committed_model":"a/two"}});
        let switch = json!({"type":"model_change","id":"2","parentId":"1","model":"b/one"});
        std::fs::write(&p, format!("{header}\n{first}\n{switch}\n")).unwrap();
        let loaded = load(&p).unwrap();
        assert_eq!(loaded.model.as_deref(), Some("b/one"));
        assert_eq!(loaded.model_chain, None);

        let progress = json!({"type":"custom","id":"3","parentId":"2","customType":"model_chain","data":{"models":["b/one","b/two"],"index":1,"committed_model":"b/two"}});
        std::fs::write(&p, format!("{header}\n{first}\n{switch}\n{progress}\n")).unwrap();
        let loaded = load(&p).unwrap();
        assert_eq!(loaded.model.as_deref(), Some("b/two"));
        assert_eq!(loaded.model_chain, Some(progress["data"].clone()));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_torn_title_slot_is_skipped() {
        let d = tmp("torn");
        let p = d.join("s.jsonl");
        let header = json!({"type":"session","version":3,"id":"a","timestamp":"t","cwd":"/"});
        let msg = json!({"type":"message","id":"1","parentId":null,"message":json!({"role":"user","content":"hi","timestamp":1})});
        let garbage = format!("{}\n", "#".repeat(TITLE_SLOT_BYTES - 1));
        assert_eq!(garbage.len(), TITLE_SLOT_BYTES);
        std::fs::write(&p, format!("{garbage}{header}\n{msg}\n")).unwrap();
        let l = load(&p).unwrap();
        assert_eq!((l.title, l.messages.len()), (None, 1));
    }

    #[test]
    fn a_damaged_middle_line_is_reported_with_its_line_and_the_entries_it_cuts_off() {
        let d = tmp("damaged");
        let p = d.join("s.jsonl");
        let header = json!({"type":"session","version":3,"id":"a","timestamp":"t","cwd":"/"});
        let msg = |id: &str, parent: Option<&str>| json!({"type":"message","id":id,"parentId":parent,"message":{"role":"user","content":id,"timestamp":1}});
        let (m1, m2, m4) = (msg("1", None), msg("2", Some("1")), msg("4", Some("3")));
        std::fs::write(&p, format!("{header}\n{m1}\n{m2}\n{{\"type\":\"message\",\"id\":\"3\",\n{m4}\n")).unwrap();
        let l = load(&p).unwrap();
        assert_eq!(l.messages.len(), 1);
        assert_eq!(l.warnings, vec!["2 earlier entries are unreachable (line 4 is damaged)".to_string()]);
    }

    #[test]
    fn branch_and_title() {
        let d = tmp("br");
        let p = d.join("s.jsonl");
        let u = |t: &str| json!({"role":"user","content":t,"timestamp":1});
        let lines = [
            json!({"type":"title","title":"x"}),
            json!({"type":"session","version":3,"id":"a","timestamp":"t","cwd":"/"}),
            json!({"type":"message","id":"1","parentId":null,"message":u("root")}),
            json!({"type":"message","id":"2","parentId":"1","message":u("abandoned")}),
            json!({"type":"message","id":"3","parentId":"1","message":u("leaf")}),
        ];
        let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(&p, body).unwrap();
        let l = load(&p).unwrap();
        let texts: Vec<_> = l
            .messages
            .iter()
            .map(|m| match m {
                Message::User { content, .. } => match &content[0] {
                    mu_base::message::Block::Text { text } => text.clone(),
                    _ => unreachable!(),
                },
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(texts, ["root", "leaf"]);
    }

    /// A session file written line by line, as the agent writes one: every entry under the one before it.
    struct Written {
        lines: Vec<String>,
        parent: Value,
        n: usize,
        users: Vec<String>,
        results: Vec<String>,
    }

    impl Written {
        fn new() -> Self {
            let header = json!({"type":"session","version":3,"id":"a","timestamp":"t","cwd":"/"});
            Self { lines: vec![header.to_string()], parent: Value::Null, n: 0, users: vec![], results: vec![] }
        }

        fn entry(&mut self, mut v: Value) -> String {
            self.n += 1;
            let id = format!("e{}", self.n);
            v["id"] = json!(id);
            v["parentId"] = self.parent.clone();
            self.parent = json!(id);
            self.lines.push(v.to_string());
            id
        }

        fn message(&mut self, m: Value) -> String {
            self.entry(json!({"type":"message","message":m}))
        }

        /// A turn: a prompt, a call, its result of `filler` bytes, and a reply.
        fn turn(&mut self, i: usize, filler: usize) {
            self.turn_with_tool(i, filler, &format!("c{i}"), |_| {});
        }

        fn timing(&mut self, timing: Timing) {
            self.entry(json!({"type":"custom","customType":"muTiming","data":timing}));
        }

        fn turn_with_tool(&mut self, i: usize, filler: usize, id: &str, after_result: impl FnOnce(&mut Self)) {
            let usage = json!({"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2,"cost":{"total":0.0}});
            let assistant = |blocks: Value, stop: &str| {
                json!({"role":"assistant","content":blocks,"api":"a","provider":"p","model":"m","usage":usage,
                       "stopReason":stop,"timestamp":2})
            };
            let user = self.message(json!({"role":"user","content":format!("q{i}"),"timestamp":1}));
            self.users.push(user);
            let call = json!([{"type":"toolCall","id":id,"name":"bash","arguments":{"command":"ls"}}]);
            self.message(assistant(call, "toolUse"));
            let result = self.message(json!({"role":"toolResult","toolCallId":id,"toolName":"bash",
                "content":[{"type":"text","text":"x".repeat(filler)}],"isError":false,"timestamp":3}));
            self.results.push(result);
            after_result(self);
            self.message(assistant(json!([{"type":"text","text":format!("a{i} {}", "y".repeat(filler / 2))}]), "stop"));
        }

        fn write(&self, path: &Path) {
            std::fs::write(path, self.lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
        }
    }

    /// Every page from the end of the conversation back to its start: the events as wire JSON, and where the earlier
    /// history ends. `reference` reads them the way `load` and `mu_base::message::history_page` do.
    fn pages(path: &Path, budget: usize, reference: bool) -> Vec<(String, Option<String>)> {
        let (mut out, mut upto) = (Vec::new(), None::<String>);
        loop {
            let (events, earlier) = if reference {
                let l = load(path).unwrap();
                mu_base::message::history_page(
                    &l.messages,
                    &l.entry_ids,
                    upto.as_deref(),
                    budget,
                    mu_base::wire::events_size,
                    Default::default(),
                )
            } else {
                history_page(path, upto.as_deref(), budget, mu_base::wire::events_size, Default::default()).unwrap()
            };
            out.push((serde_json::to_string(&events).unwrap(), earlier.clone()));
            let Some(e) = earlier else { return out };
            upto = Some(e);
            assert!(out.len() < 5_000, "paging does not end");
        }
    }

    fn assert_same_pages(w: &Written, what: &str) {
        let d = tmp("pages");
        let p = d.join("s.jsonl");
        w.write(&p);
        assert!(pages(&p, 700, true).len() > 1, "{what}: the session is paged");
        for budget in [1, 700, 5_000, 60_000, usize::MAX / 4] {
            assert_eq!(pages(&p, budget, false), pages(&p, budget, true), "{what}, budget {budget}");
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn pages_are_what_load_and_history_page_give_for_a_plain_session() {
        let mut w = Written::new();
        (1..=40).for_each(|i| w.turn(i, 50 + i * 37 % 400));
        assert_same_pages(&w, "linear");
    }

    #[test]
    fn a_turn_mark_after_a_model_change_includes_the_previous_reply() {
        let d = tmp("turn-mark-page");
        let p = d.join("s.jsonl");
        let mut w = Written::new();
        w.turn(1, 200);
        let mark = w.entry(json!({"type":"model_change","model":"p/m"}));
        w.turn(2, 200);
        w.write(&p);
        let (page, _) = history_page(&p, Some(&mark), 4096, mu_base::wire::events_size, Default::default()).unwrap();
        let text = serde_json::to_string(&page).unwrap();
        assert!(text.contains("a1 "));
        assert!(!text.contains("q2"));
        std::fs::remove_dir_all(d).unwrap();
    }

    fn timings_in(page: &[AgentEvent]) -> Vec<Timing> {
        page.iter().filter_map(|e| if let AgentEvent::Timing(t) = e { Some(t.clone()) } else { None }).collect()
    }

    #[test]
    fn timed_pages_include_the_gap_after_a_message_cursor_but_stop_at_a_non_message_cursor() {
        let d = tmp("timed-pages");
        let p = d.join("s.jsonl");
        let mut w = Written::new();
        w.turn(1, 200);
        let reply = w.parent.as_str().unwrap().to_owned();
        let turn = Timing::Turn { started_ms: 10, duration_ms: Some(50) };
        let job = |name: &str| Timing::Job { name: name.into(), started_ms: 70, duration_ms: 20 };
        w.timing(turn.clone());
        let mark = w.entry(json!({"type":"model_change","model":"p/m"}));
        w.timing(job("before malformed"));
        w.message(json!({"role":"invalid"}));
        w.timing(job("after malformed"));
        w.turn(2, 200);
        w.timing(Timing::Turn { started_ms: 100, duration_ms: None });
        w.write(&p);

        let read = |upto: Option<&str>, budget| {
            timed_history_page(&p, upto, budget, mu_base::wire::events_size, Default::default()).unwrap()
        };
        let (full, _) = read(None, 10_000);
        assert_eq!(timings_in(&full), [turn.clone(), job("before malformed"), job("after malformed")]);
        let end = full.iter().position(|event| matches!(event, AgentEvent::BlockEnd)).unwrap();
        assert_eq!(timings_in(&full[end + 1..end + 4]), timings_in(&full));
        assert!(matches!(full[end + 4], AgentEvent::TurnMark { .. }));

        let (latest, earlier) = read(None, 1);
        assert_eq!(earlier.as_deref(), Some(reply.as_str()));
        assert_eq!(timings_in(&latest), [job("after malformed")]);
        let (mut previous, beginning) = read(earlier.as_deref(), 1);
        assert_eq!(beginning, None);
        assert_eq!(timings_in(&previous), [turn.clone(), job("before malformed")]);
        previous.extend(latest);
        assert_eq!(serde_json::to_value(previous).unwrap(), serde_json::to_value(full).unwrap());
        let (at_mark, _) = read(Some(mark.as_str()), 10_000);
        assert_eq!(timings_in(&at_mark), [turn]);
        let (legacy, _) = history_page(&p, None, 10_000, mu_base::wire::events_size, Default::default()).unwrap();
        assert!(timings_in(&legacy).is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn completed_tool_timings_follow_the_matching_result_even_when_turns_reuse_the_id() {
        let d = tmp("timed-tools");
        let p = d.join("s.jsonl");
        let mut w = Written::new();
        let tool = |duration_ms| Timing::Tool { id: "same".into(), started_ms: 100, duration_ms };
        let completed = tool(Some(42));
        w.turn_with_tool(1, 10, "same", |_| {});
        w.turn_with_tool(2, 20, "same", |w| {
            w.timing(tool(None));
            w.timing(Timing::Job { name: "job".into(), started_ms: 80, duration_ms: 30 });
            w.timing(completed.clone());
        });
        w.turn_with_tool(3, 30, "same", |_| {});
        w.write(&p);

        let (page, _) = timed_history_page(&p, None, 10_000, mu_base::wire::events_size, Default::default()).unwrap();
        let durations: Vec<_> = page
            .windows(2)
            .filter_map(|pair| match pair {
                [AgentEvent::ToolEnd { id, output, .. }, next] if id == "same" => {
                    let timing = if let AgentEvent::Timing(Timing::Tool { duration_ms, .. }) = next {
                        *duration_ms
                    } else {
                        None
                    };
                    Some((output.text.len(), timing))
                }
                _ => None,
            })
            .collect();
        assert_eq!(durations, [(10, None), (20, Some(42)), (30, None)]);
        let (result_page, _) =
            timed_history_page(&p, Some(&w.results[1]), 1, mu_base::wire::events_size, Default::default()).unwrap();
        assert!(matches!(
            result_page.as_slice(),
            [.., AgentEvent::ToolEnd { .. }, AgentEvent::Timing(t), AgentEvent::Timing(Timing::Job { .. })]
                if t == &completed
        ));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn timed_pages_use_the_active_compaction_window_and_ignore_orphan_tool_timings() {
        let d = tmp("timed-compaction");
        let p = d.join("s.jsonl");
        let mut w = Written::new();
        w.turn(1, 10);
        w.timing(Timing::Turn { started_ms: 10, duration_ms: Some(5) });
        w.turn_with_tool(2, 10, "orphan", |w| {
            w.timing(Timing::Tool { id: "orphan".into(), started_ms: 20, duration_ms: Some(25) });
        });
        let fork = w.parent.clone();
        w.timing(Timing::Turn { started_ms: 20, duration_ms: Some(50) });
        w.parent = fork;
        let kept = w.results[1].clone();
        w.entry(json!({"type":"compaction","summary":"s","firstKeptEntryId":kept,"tokensBefore":1}));
        w.turn(3, 10);
        let active = Timing::Turn { started_ms: 50, duration_ms: Some(70) };
        w.timing(active.clone());
        w.write(&p);

        let (page, _) = timed_history_page(&p, None, 10_000, mu_base::wire::events_size, Default::default()).unwrap();
        assert_eq!(timings_in(&page), [active]);
        assert!(!page.iter().any(|e| matches!(e, AgentEvent::ToolEnd { id, .. } if id == "orphan")));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn pages_follow_the_active_branch_only() {
        let mut w = Written::new();
        (1..=12).for_each(|i| w.turn(i, 200));
        let fork = w.parent.clone();
        w.message(json!({"role":"user","content":"abandoned","timestamp":1}));
        w.message(json!({"role":"user","content":"abandoned too","timestamp":1}));
        w.parent = fork;
        (13..=20).for_each(|i| w.turn(i, 200));
        assert_same_pages(&w, "branch");
    }

    #[test]
    fn pages_stop_at_the_latest_compactions_first_kept_entry() {
        let mut w = Written::new();
        (1..=24).for_each(|i| w.turn(i, 300));
        let kept = w.users[9].clone();
        w.entry(json!({"type":"compaction","summary":"s","firstKeptEntryId":kept,"tokensBefore":1}));
        (25..=30).for_each(|i| w.turn(i, 300));
        assert_same_pages(&w, "compaction at a prompt");

        // The window may begin at a result whose call went with the summary: it is dropped, as `load` drops it.
        let mut w = Written::new();
        (1..=10).for_each(|i| w.turn(i, 300));
        let kept = w.results[4].clone();
        w.entry(json!({"type":"compaction","summary":"s","firstKeptEntryId":kept,"tokensBefore":1}));
        (11..=14).for_each(|i| w.turn(i, 300));
        assert_same_pages(&w, "compaction at an orphan result");

        let mut w = Written::new();
        (1..=6).for_each(|i| w.turn(i, 300));
        w.entry(json!({"type":"compaction","summary":"s","firstKeptEntryId":"nowhere","tokensBefore":1}));
        (7..=9).for_each(|i| w.turn(i, 300));
        assert_same_pages(&w, "compaction that names no entry");
    }

    #[test]
    fn pages_skip_what_load_skips_and_turn_reminders_into_messages() {
        let mut w = Written::new();
        (1..=5).for_each(|i| w.turn(i, 200));
        w.entry(json!({"type":"custom_message","customType":"x","content":"remember this","display":true}));
        w.message(json!({"role":"system","content":"a system prompt"}));
        w.message(json!({"role":"user"}));
        w.lines.push("{ this line is damaged".into());
        w.entry(json!({"type":"custom_message","customType":"x","content":[{"type":"text","text":"in blocks"}]}));
        w.entry(json!({"type":"custom_message","customType":"x","content":7}));
        w.entry(json!({"type":"model_change","model":"p/m"}));
        (6..=12).for_each(|i| w.turn(i, 200));
        assert_same_pages(&w, "skipped entries");
    }

    #[test]
    fn a_session_that_grows_or_is_rewritten_is_paged_afresh() {
        let d = tmp("pages-growth");
        let p = d.join("s.jsonl");
        let mut w = Written::new();
        (1..=10).for_each(|i| w.turn(i, 300));
        w.write(&p);
        assert_eq!(pages(&p, 2_000, false), pages(&p, 2_000, true));
        // appended to: the page at the end holds the new turns
        (11..=16).for_each(|i| w.turn(i, 300));
        w.write(&p);
        assert_eq!(pages(&p, 2_000, false), pages(&p, 2_000, true));
        let last = history_page(&p, None, usize::MAX / 4, mu_base::wire::events_size, Default::default()).unwrap().0;
        assert!(serde_json::to_string(&last).unwrap().contains("a16"));
        // a line written in two parts: what is there is read, and the rest is read once it is written
        let mut file = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        std::io::Write::write_all(&mut file, b"{\"type\":\"message\",\"id\":\"half").unwrap();
        assert_eq!(pages(&p, 2_000, false), pages(&p, 2_000, true));
        w.write(&p);
        // shorter, with other bytes at the offsets the index holds
        let mut w = Written::new();
        (1..=4).for_each(|i| w.turn(i, 900));
        w.write(&p);
        assert_eq!(pages(&p, 2_000, false), pages(&p, 2_000, true));
        // longer, with other bytes at the offsets the index holds
        let mut w = Written::new();
        (1..=30).for_each(|i| w.turn(i, 120));
        w.write(&p);
        assert_eq!(pages(&p, 2_000, false), pages(&p, 2_000, true));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_page_deep_in_a_big_session_reads_the_page_and_not_the_file() {
        let d = tmp("pages-cost");
        let p = d.join("s.jsonl");
        let mut w = Written::new();
        (1..=500).for_each(|i| w.turn(i, 8 * 1024));
        w.write(&p);
        let file = std::fs::metadata(&p).unwrap().len();
        assert!(file > 6 * 1024 * 1024, "the session is big: {file} bytes");
        let budget = 128 * 1024;
        let read = |upto: Option<&str>| {
            let before = (READ_BYTES.with(|c| c.get()), READ_ENTRIES.with(|c| c.get()));
            let (_, earlier) = history_page(&p, upto, budget, mu_base::wire::events_size, Default::default()).unwrap();
            let after = (READ_BYTES.with(|c| c.get()), READ_ENTRIES.with(|c| c.get()));
            (earlier, after.0 - before.0, after.1 - before.1)
        };
        // the first page reads the file once, for its index
        let (mut upto, first, _) = read(None);
        assert!(first >= file, "the index reads the file once: {first} of {file}");
        let mut deepest = (0, 0);
        for _ in 0..25 {
            let (earlier, bytes, entries) = read(upto.as_deref());
            deepest = (deepest.0.max(bytes), deepest.1.max(entries));
            upto = earlier;
            assert!(upto.is_some(), "the session goes further back");
        }
        let (bytes, entries) = deepest;
        assert!(bytes <= 8 * budget as u64, "a page read {bytes} bytes for a budget of {budget}");
        assert!(entries <= 200, "a page deserialized {entries} entries");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn load_collects_active_chain_usage_before_and_after_compaction() {
        let d = tmp("compacted-cost");
        let p = d.join("s.jsonl");
        let mut w = Written::new();
        let reply = |cost: f64| {
            json!({
                "role":"assistant", "content":[], "api":"a", "provider":"p", "model":"m",
                "usage":{"cost":{"total":cost}}, "stopReason":"stop", "timestamp":2
            })
        };
        w.message(json!(Message::user("first")));
        let fork = w.message(reply(10.25));
        w.message(reply(99.0));
        w.parent = json!(fork);
        let kept = w.message(json!(Message::user("second")));
        w.message(reply(2.5));
        w.entry(json!({"type":"compaction", "summary":"sum", "firstKeptEntryId":kept, "tokensBefore":1000}));
        w.message(json!(Message::user("third")));
        w.message(reply(1.25));
        w.write(&p);
        let loaded = load(&p).unwrap();
        assert_eq!(loaded.messages.len(), 4, "only messages from firstKeptEntryId onward are kept in memory");
        let costs: Vec<_> = loaded.usage.iter().map(|u| u.usage.cost.total).collect();
        assert_eq!(costs, [10.25, 2.5, 1.25]);
        std::fs::remove_dir_all(d).unwrap();
    }
}
