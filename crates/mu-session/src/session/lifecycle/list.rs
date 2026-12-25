//! `session_list` and `session_action` for a host that does not hold the session.

use super::reducer::{Holder, State, project};
use super::route;
use super::store::{Missing, Store, Writer, offer_current, unrecorded};
use crate::session::list::{self, id_of};
use crate::session::owner;
use mu_base::lifecycle::*;
use mu_base::message::{Block, Message};
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const PAGE_SIZE: usize = 40;
const QUERY_BYTES: usize = 4096;
/// Raw title or first prompt kept per session. Redaction runs on this before the row cuts it, so a secret at
/// the cut is still whole.
const TITLE_CHARS: usize = 4096;
const SUMMARIES_MAX: usize = 16 * 1024;

/// What a row takes from a session file.
struct Summary {
    /// The title, else the first prompt, unredacted.
    title: String,
    cwd: Option<PathBuf>,
    subagent: bool,
}

type Summaries = HashMap<PathBuf, (SystemTime, u64, Arc<Summary>)>;
/// Read summaries by file, so that paging and typing a query do not open every transcript again. An entry holds
/// while the file keeps its modification time and length.
static SUMMARIES: Mutex<Option<Summaries>> = Mutex::new(None);

fn summary(path: &Path, modified: SystemTime, len: u64) -> Option<Arc<Summary>> {
    let mut all = SUMMARIES.lock().unwrap_or_else(|e| e.into_inner());
    let all = all.get_or_insert_with(HashMap::new);
    if let Some((m, l, s)) = all.get(path)
        && (*m, *l) == (modified, len)
    {
        return Some(s.clone());
    }
    let info = list::info(path)?;
    let title = match info.title.filter(|t| !t.trim().is_empty()) {
        Some(title) => title.chars().take(TITLE_CHARS).collect(),
        // `info` cuts the prompt short, which could leave half a secret.
        None if !info.first_prompt.is_empty() => first_prompt(path),
        None => String::new(),
    };
    let found = Arc::new(Summary { title, cwd: info.cwd, subagent: owner::header_parent(path).is_some() });
    if all.len() >= SUMMARIES_MAX {
        all.clear();
    }
    all.insert(path.to_path_buf(), (modified, len, found.clone()));
    Some(found)
}

fn first_prompt(path: &Path) -> String {
    use std::io::BufRead;
    let Ok(file) = std::fs::File::open(path) else { return String::new() };
    let text = |line: String| -> Option<String> {
        let mut v: serde_json::Value = serde_json::from_str(&line).ok()?;
        if v["type"] != "message" || v["message"]["role"] != "user" {
            return None;
        }
        let Message::User { content, .. } = serde_json::from_value(v["message"].take()).ok()? else { return None };
        content.into_iter().find_map(|b| match b {
            Block::Text { text } if !text.is_empty() => Some(text.replace('\n', " ")),
            _ => None,
        })
    };
    let found = io::BufReader::new(file).lines().map_while(Result::ok).find_map(text);
    found.unwrap_or_default().chars().take(TITLE_CHARS).collect()
}

fn shown_title(summary: &Summary) -> String {
    let cwd = summary.cwd.as_deref().unwrap_or(Path::new(""));
    mu_base::secrets::redact(&summary.title, cwd).text.chars().take(512).collect()
}

fn state_of(record: io::Result<Record>, holder: &Holder) -> (Group, Observation) {
    match record {
        Ok(record) => project(&record, holder),
        // Visible wherever Active rows are, until repaired.
        Err(_) => (Group::Idle, Observation::Unavailable { reason: Refusal::Unavailable }),
    }
}

/// The ids that have a `<id>.json` in `dir`, read once for a whole listing.
fn ids_in(dir: &Path) -> io::Result<HashSet<String>> {
    let mut ids = HashSet::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ids),
        Err(e) => return Err(e),
    };
    for entry in entries {
        if let Some(id) = entry?.file_name().to_str().and_then(|s| s.strip_suffix(".json")) {
            ids.insert(id.to_owned());
        }
    }
    Ok(ids)
}

impl Store {
    fn holder(&self, path: &Path) -> Holder {
        owner::lifecycle_holder(self.home(), path)
    }

    /// `None` for what is not an inbox item: a subagent's or print run's session, or a draft with
    /// nothing sent.
    fn row(
        &self,
        path: &Path,
        modified: SystemTime,
        holder: &Holder,
        (group, observation): (Group, Observation),
        summary: &Summary,
        title: String,
    ) -> Option<SessionRow> {
        if summary.subagent || title.is_empty() && *holder == Holder::Dormant {
            return None;
        }
        Some(SessionRow {
            id: SessionId(id_of(path)),
            path: path.to_path_buf(),
            title,
            cwd: summary.cwd.as_ref().map(|c| c.to_string_lossy().into_owned()).unwrap_or_default(),
            modified: modified.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64),
            group,
            observation,
        })
    }

    /// Newest first, ties by id. The scope and query apply before paging. Session files are read only
    /// for rows in scope.
    pub fn list(&self, args: &ListArgs) -> Result<ListPage, String> {
        if args.query.len() > QUERY_BYTES {
            return Err("session search is too long".into());
        }
        let after: Option<(SystemTime, String)> = args
            .cursor
            .as_deref()
            .map(|c| serde_json::from_str(c).map_err(|_| "invalid session cursor".to_string()))
            .transpose()?;
        self.initialize().map_err(|e| format!("cannot set up session state: {e}"))?;
        let boundary = self.boundary().map_err(|e| format!("cannot read session state: {e}"))?;
        let mut paths = self.session_files().map_err(|e| format!("cannot read the sessions: {e}"))?;
        // Which sessions have a record, so that the rest are not looked up one by one. `None`: look up each.
        let recorded = ids_in(&self.root()).ok();
        let has_record = |id: &str| recorded.as_ref().is_none_or(|r| r.contains(id));
        if !args.query.is_empty() && paths.iter().any(|p| id_of(p) == args.query) {
            paths.retain(|p| id_of(p) == args.query);
        } else if args.scope == Scope::Active
            && recorded.is_some()
            && let Ok(running) = ids_in(&self.home().profile_home().join("run"))
        {
            // Imported transcripts can be skipped before stat or locking unless a record or live owner can
            // override their membership.
            paths.retain(|p| {
                let id = id_of(p);
                has_record(&id) || running.contains(&id) || !unrecorded(p, boundary.as_ref()).is_archived()
            });
        }
        let mut files: Vec<(SystemTime, String, PathBuf, u64)> = paths
            .into_iter()
            .filter_map(|p| {
                let meta = std::fs::metadata(&p).ok()?;
                Some((meta.modified().ok()?.max(UNIX_EPOCH), id_of(&p), p, meta.len()))
            })
            .collect();
        files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let terms: Vec<String> = args.query.split_whitespace().map(str::to_lowercase).collect();
        let mut seen = HashSet::new();
        let mut page = ListPage::default();
        let mut last = None;
        for (modified, id, path, len) in files {
            if !seen.insert(id.clone())
                || after.as_ref().is_some_and(|(m, i)| (std::cmp::Reverse(modified), &id) <= (std::cmp::Reverse(*m), i))
            {
                continue;
            }
            // Text does not depend on who holds the session, so a query is matched before anything is locked.
            let shown = if terms.is_empty() {
                None
            } else {
                let Some(summary) = summary(&path, modified, len) else { continue };
                let title = shown_title(&summary);
                let cwd = summary.cwd.as_ref().map(|c| c.to_string_lossy().to_lowercase()).unwrap_or_default();
                let fields = [id.to_lowercase(), title.to_lowercase(), cwd];
                if !terms.iter().all(|t| fields.iter().any(|f| f.contains(t))) {
                    continue;
                }
                Some((summary, title))
            };
            let holder = self.holder(&path);
            let record = if has_record(&id) { self.recorded(&path) } else { Ok(None) };
            let record = record.map(|r| r.map_or_else(|| unrecorded(&path, boundary.as_ref()), |(r, _)| r));
            let state = state_of(record, &holder);
            let archived = state.0 == Group::Archived;
            if match args.scope {
                Scope::Active => archived,
                Scope::Archived => !archived,
                Scope::All => false,
            } {
                continue;
            }
            if has_record(&id) && self.is_transient(&path) {
                continue;
            }
            let Some((summary, title)) = shown.or_else(|| {
                let summary = summary(&path, modified, len)?;
                let title = shown_title(&summary);
                Some((summary, title))
            }) else {
                continue;
            };
            let Some(row) = self.row(&path, modified, &holder, state, &summary, title) else { continue };
            if page.rows.len() == PAGE_SIZE {
                page.next_cursor = Some(serde_json::to_string(&last).map_err(|e| e.to_string())?);
                break;
            }
            last = Some((modified, id));
            page.rows.push(row);
        }
        Ok(page)
    }

    /// The current row of one session.
    pub fn current_row(&self, path: &Path) -> Option<SessionRow> {
        let meta = std::fs::metadata(path).ok()?;
        let modified = meta.modified().ok()?;
        let holder = self.holder(path);
        let state = state_of(self.load(path).map(|(r, _)| r), &holder);
        if self.is_transient(path) {
            return None;
        }
        let summary = summary(path, modified.max(UNIX_EPOCH), meta.len())?;
        let title = shown_title(&summary);
        self.row(path, modified, &holder, state, &summary, title)
    }

    /// Applies a client's action: to a dormant session here, to a held one by handing it to the
    /// holder's `Coordinator` over its socket. Blocks; call it off the agent's thread.
    pub fn act(&self, args: &ActionArgs, now: i64) -> ActionReply {
        let refused = |refusal, row| ActionReply::Refused { refusal, row };
        let path = match self.resolve(&args.session) {
            Ok(path) => path,
            Err(Missing::NotFound) => return refused(Refusal::Changed, None),
            Err(Missing::Ambiguous) => return refused(Refusal::Unavailable, None),
        };
        let outcome = self.act_on(&path, args, now);
        if outcome == Err(Refusal::Busy) && matches!(self.holder(&path), Holder::Live(_)) {
            let socket = self.home().profile_home().join("run").join(format!("{}.sock", args.session.0));
            return route::forward(&socket, args).unwrap_or_else(|refusal| refused(refusal, self.current_row(&path)));
        }
        let row = self.current_row(&path);
        match (outcome, row) {
            (Ok(()), Some(row)) => ActionReply::Done { row },
            (Ok(()), None) => refused(Refusal::Changed, None),
            (Err(refusal), row) => refused(refusal, row),
        }
    }

    fn act_on(&self, path: &Path, args: &ActionArgs, now: i64) -> Result<(), Refusal> {
        self.initialize().map_err(|_| Refusal::Unavailable)?;
        let writer = Writer::dormant(path).map_err(|e| match (e.kind(), self.holder(path)) {
            (std::io::ErrorKind::WouldBlock, Holder::Legacy { .. }) => Refusal::Unsupported,
            (std::io::ErrorKind::WouldBlock, Holder::Live(_)) => Refusal::Busy,
            (std::io::ErrorKind::NotFound, _) => Refusal::Changed,
            _ => Refusal::Unavailable,
        })?;
        let (record, last) = self.load(path).map_err(|_| Refusal::Unavailable)?;
        if last.as_ref() == Some(&args.operation) {
            return Ok(());
        }
        if let Request::Accept { offer } = &args.request
            && !offer_current(path, &offer.reply)
        {
            return Err(Refusal::Changed);
        }
        let next = State::new(record).request(None, &args.request, now)?;
        self.write(&writer, &next.record, Some(&args.operation)).map_err(|_| Refusal::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_common::paths::Home;
    use serde_json::json;

    fn write(path: &Path, lines: &[serde_json::Value]) {
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn a_row_and_a_search_show_no_secret_from_a_title_or_a_long_first_prompt() {
        let dir = mu_testutil::tmp();
        let bucket = Home::at(dir.path()).profile_home().join("sessions/p");
        std::fs::create_dir_all(&bucket).unwrap();
        let store = Store::new(Home::at(dir.path()));
        let token = format!("ghp_{}", "e5F6".repeat(9));
        // The token straddles the 80 characters a prompt is usually cut at.
        let prompt = format!("{} {token} tail", "x".repeat(60));
        let header = |id: &str| json!({"type":"session","version":3,"id":id,"cwd":"/work"});
        let user = json!({"type":"message","id":"m","parentId":null,
            "message":{"role":"user","content":[{"type":"text","text":prompt}],"timestamp":1}});
        write(&bucket.join("9999-01-01_prompt.jsonl"), &[header("prompt"), user.clone()]);
        let titled = bucket.join("9999-01-01_titled.jsonl");
        write(&titled, &[json!({"type":"title","v":1,"title":format!("deploy {token}")}), header("titled"), user]);

        let list =
            |query: &str| store.list(&ListArgs { scope: Scope::All, query: query.into(), cursor: None }).unwrap().rows;
        let shown = serde_json::to_string(&list("")).unwrap();
        assert!(!shown.contains("ghp_"), "{shown}");
        assert!(shown.contains("[REDACTED:"), "{shown}");
        assert!(list("ghp_").is_empty(), "a search must not say whether a secret is there");
        let row = store.current_row(&titled).unwrap();
        assert!(!row.title.contains("ghp_"), "{}", row.title);
    }

    #[test]
    fn a_changed_session_file_is_read_again() {
        let dir = mu_testutil::tmp();
        let bucket = Home::at(dir.path()).profile_home().join("sessions/p");
        std::fs::create_dir_all(&bucket).unwrap();
        let store = Store::new(Home::at(dir.path()));
        let path = bucket.join("9999-01-01_renamed.jsonl");
        let header = json!({"type":"session","version":3,"id":"renamed","cwd":"/work"});
        let title = |t: &str| json!({"type":"title_change","title":t});
        write(&path, &[header.clone(), title("before")]);
        assert_eq!(store.current_row(&path).unwrap().title, "before");
        write(&path, &[header, title("before"), title("after the rename")]);
        assert_eq!(store.current_row(&path).unwrap().title, "after the rename");
    }
}
