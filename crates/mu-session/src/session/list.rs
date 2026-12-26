//! Finding session files: ids, lookup by id or prefix, and the list of recent sessions.
use super::format::{TITLE_SLOT_BYTES, slot_title};
use mu_base::message::Message;
use mu_common::paths;
use serde_json::Value;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};

/// `--profile <name> ` (trailing space) when a profile is active, else empty: for resume hints.
pub fn profile_flag() -> String {
    mu_common::paths::profile().map(|p| format!("--profile {p} ")).unwrap_or_default()
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SessionInfo {
    pub path: PathBuf,
    pub title: Option<String>,
    pub first_prompt: String,
    pub modified: std::time::SystemTime,
    /// Working directory recorded in the session header.
    pub cwd: Option<PathBuf>,
    /// The PRs the session is linked to and its GitHub origin, from the small file next to it.
    #[serde(default)]
    pub prs: mu_base::prlink::PrMeta,
}

pub use mu_base::live::id_of;

/// The newest session of `cwd` that has content and a readable header: a crash can leave a newer,
/// empty or torn file behind, and that one is not what `--continue` means.
pub fn latest_for(cwd: &Path) -> Option<PathBuf> {
    let mut files = jsonl_files(&paths::session_dir(cwd));
    files.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    files.into_iter().find(|p| {
        std::fs::metadata(p).is_ok_and(|m| m.len() > 0) && read_info(p.clone()).is_some_and(|s| s.cwd.is_some())
    })
}

/// A session file name is one path component ending in `.jsonl`, with characters from
/// `[A-Za-z0-9._-]` and no leading dot.
pub fn valid_file_name(name: &str) -> bool {
    name.strip_suffix(".jsonl").is_some_and(|stem| {
        !stem.is_empty()
            && !stem.starts_with('.')
            && stem.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    })
}

/// A session id is `[A-Za-z0-9-]+`: nothing that could name a path.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Why no single session file matched.
#[derive(Debug)]
pub enum FindError {
    Empty,
    Invalid(String),
    NotFound(String),
    Ambiguous { id: String, matches: Vec<String> },
    Io(std::io::Error),
}

impl std::fmt::Display for FindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => f.write_str("empty session argument"),
            Self::Invalid(id) => write!(f, "invalid session id `{id}`"),
            Self::NotFound(id) => write!(f, "session {id} not found"),
            Self::Ambiguous { id, matches } => {
                write!(f, "session id `{id}` is ambiguous; matches: {}", matches.join(", "))
            }
            Self::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for FindError {}

/// Session file for `arg`: an existing `.jsonl` file, else a session id (or id prefix).
pub fn find(cwd: &Path, arg: &Path) -> Result<PathBuf, FindError> {
    let Some(s) = arg.to_str().filter(|s| !s.trim().is_empty()) else {
        return Err(FindError::Empty);
    };
    if arg.is_file() && arg.extension().is_some_and(|x| x == "jsonl") {
        return Ok(arg.to_path_buf());
    }
    find_id(cwd, s)
}

/// Session file for an id or unique id prefix, searched in `cwd`'s sessions first and then in
/// every other project's. Never treats `id` as a path.
pub fn find_id(cwd: &Path, id: &str) -> Result<PathBuf, FindError> {
    if !valid_id(id) {
        return Err(FindError::Invalid(id.to_string()));
    }
    let own = paths::session_dir(cwd);
    let root = own.parent().ok_or_else(|| FindError::NotFound(id.to_string()))?;
    let matches_in = |d: &Path| -> Vec<PathBuf> {
        let Ok(rd) = std::fs::read_dir(d) else { return vec![] };
        let mut v: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
                p.extension().is_some_and(|x| x == "jsonl")
                    && stem.rsplit_once('_').is_some_and(|(_, sid)| sid.starts_with(id))
            })
            .collect();
        v.sort();
        v
    };
    let mut found = matches_in(&own);
    if found.is_empty() {
        let others = std::fs::read_dir(root).map_err(FindError::Io)?;
        for d in others.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| *p != own && p.is_dir()) {
            found.extend(matches_in(&d));
        }
    }
    match found.len() {
        0 => Err(FindError::NotFound(id.to_string())),
        1 => Ok(found.remove(0)),
        _ => Err(FindError::Ambiguous { id: id.to_string(), matches: found.iter().map(|p| id_of(p)).collect() }),
    }
}

fn jsonl_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "jsonl")).collect()
}

/// `read_info` for other modules: title, working directory, first prompt and last write.
pub fn info(path: &Path) -> Option<SessionInfo> {
    read_info(path.to_path_buf())
}

/// Title, working directory and first prompt of one session file; reads only its first lines.
fn read_info(path: PathBuf) -> Option<SessionInfo> {
    read_session(path, false)
}

/// A live row only needs the title slot, except for legacy files and a terminal's first-prompt fallback.
pub fn live_title(path: &Path, prompt_fallback: bool) -> Option<String> {
    if prompt_fallback {
        let file = std::io::BufReader::new(File::open(path).ok()?);
        let fields = read_fields(file, Fields::LiveTitle)?;
        return fields.title.or_else(|| Some(fields.first_prompt).filter(|p| !p.is_empty()));
    }
    let mut slot = [0; TITLE_SLOT_BYTES];
    let mut file = File::open(path).ok()?;
    if std::io::Read::read_exact(&mut file, &mut slot).is_ok()
        && let Ok(v) = serde_json::from_slice::<Value>(&slot)
        && v["type"] == "title"
        && v["title"].is_string()
    {
        return slot_title(&v);
    }
    std::io::Seek::rewind(&mut file).ok()?;
    read_fields(std::io::BufReader::new(file), Fields::LiveTitle)?.title
}

/// The desktop's untitled live rows use the same fallback as their recent-session cards.
pub fn live_first_prompt(path: &Path) -> Option<String> {
    use std::io::BufRead;
    std::io::BufReader::new(File::open(path).ok()?).lines().map_while(Result::ok).find_map(|line| {
        let v: Value = serde_json::from_str(&line).ok()?;
        (v["type"] == "message").then(|| prompt_text(v, false)).flatten().filter(|s| !s.is_empty())
    })
}

fn read_session(path: PathBuf, roots_only: bool) -> Option<SessionInfo> {
    let modified = path.metadata().ok()?.modified().ok()?;
    let f = std::io::BufReader::new(File::open(&path).ok()?);
    let Header { title, first_prompt, cwd } = read_fields(f, Fields::Full { roots_only })?;
    let prs = super::prs::read(&path);
    Some(SessionInfo { path, title, first_prompt, modified, cwd, prs })
}

struct Header {
    title: Option<String>,
    first_prompt: String,
    cwd: Option<PathBuf>,
}

enum Fields {
    Full { roots_only: bool },
    LiveTitle,
    MobileRecent,
    DesktopRecent,
}

fn prompt_text(mut entry: Value, mobile: bool) -> Option<String> {
    if entry["message"]["role"] != "user" {
        return None;
    }
    let Message::User { content, .. } = serde_json::from_value(entry["message"].take()).ok()? else { return None };
    let plain = content.into_iter().find_map(|b| match b {
        mu_base::message::Block::Text { text } if mobile => {
            text.lines().map(str::trim).find(|s| !s.is_empty()).map(String::from)
        }
        mu_base::message::Block::Text { text } => Some(text.replace('\n', " ")),
        _ => None,
    })?;
    Some(plain.chars().take(80).collect())
}

fn read_fields(f: impl std::io::BufRead, fields: Fields) -> Option<Header> {
    let roots_only = !matches!(fields, Fields::Full { roots_only: false } | Fields::LiveTitle);
    let mobile = matches!(fields, Fields::LiveTitle | Fields::MobileRecent);
    let mut title = None;
    let mut has_slot = false;
    let mut cwd = None;
    let mut first_prompt = String::new();
    for (i, l) in std::io::BufRead::lines(f).map_while(Result::ok).enumerate() {
        let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
        match v["type"].as_str() {
            Some("title") if i == 0 => {
                // A fixed-width slot is rewritten in place. Even an empty one is authoritative.
                has_slot = l.len() + 1 == TITLE_SLOT_BYTES && v["title"].is_string();
                title = slot_title(&v);
            }
            Some("session") if roots_only && v["parentSession"].is_string() => return None,
            Some("session") => cwd = v["cwd"].as_str().map(PathBuf::from),
            Some("title_change") if !has_slot => title = slot_title(&v),
            Some("message") if first_prompt.is_empty() => {
                first_prompt = prompt_text(v, mobile).unwrap_or_default();
            }
            _ => {}
        }
        let titled = !matches!(fields, Fields::Full { .. })
            && title.is_some()
            && (matches!(fields, Fields::LiveTitle) || cwd.is_some());
        if titled || (has_slot || title.is_some()) && !first_prompt.is_empty() {
            break;
        }
    }
    Some(Header { title, first_prompt, cwd })
}

/// Working directory recorded in a session's header.
pub fn header_cwd(path: &Path) -> Option<PathBuf> {
    read_info(path.to_path_buf())?.cwd
}

/// The directory the session last worked in: the newest `cwd_change` on its active branch (a switch
/// on a rewound branch does not count), else `None` (it never switched, so the header's is the one).
/// Loads the session, so call it once on resume, not per listing.
pub fn last_cwd(path: &Path) -> Option<PathBuf> {
    super::format::load(path).ok()?.cwd
}

/// The newest `limit` top-level sessions in one project or across all projects, newest first.
/// Timestamped file names let us stop reading once enough matching sessions are found.
pub fn list_recent(cwd: &Path, only_cwd: Option<&Path>, limit: usize) -> Vec<SessionInfo> {
    list_recent_in(&paths::Home::from_env(), cwd, only_cwd, limit)
}

/// `list_recent` over `home`'s profile's sessions.
pub fn list_recent_in(home: &paths::Home, cwd: &Path, only_cwd: Option<&Path>, limit: usize) -> Vec<SessionInfo> {
    recent(session_files(home, cwd, only_cwd), only_cwd, limit, |path| read_session(path, true))
}

/// Desktop cards use the whole first prompt only as a fallback. PRs come from the live roster.
pub fn list_recent_rows_in(
    home: &paths::Home,
    cwd: &Path,
    limit: usize,
    live: &HashSet<String>,
    cached: &[SessionInfo],
) -> Vec<SessionInfo> {
    let mut files = session_files(home, cwd, None);
    files.retain(|p| !live.contains(&id_of(p)));
    let cached: HashMap<_, _> = cached.iter().map(|r| ((r.path.as_path(), r.modified), r)).collect();
    recent(files, None, limit, |path| {
        let modified = path.metadata().ok()?.modified().ok()?;
        if let Some(&row) = cached.get(&(path.as_path(), modified)) {
            return Some(row.clone());
        }
        let f = std::io::BufReader::new(File::open(&path).ok()?);
        let Header { title, first_prompt, cwd } = read_fields(f, Fields::DesktopRecent)?;
        Some(SessionInfo { path, title, first_prompt, modified, cwd, prs: Default::default() })
    })
}

fn session_files(home: &paths::Home, cwd: &Path, only_cwd: Option<&Path>) -> Vec<PathBuf> {
    let own = home.session_dir(cwd);
    let dirs: Vec<PathBuf> = match only_cwd {
        Some(c) => vec![home.session_dir(c)],
        None => match own.parent().and_then(|r| std::fs::read_dir(r).ok()) {
            Some(rd) => rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_dir()).collect(),
            None => return vec![],
        },
    };
    dirs.iter().flat_map(|d| jsonl_files(d)).collect()
}

/// A session opened but never used is not conversation history.
pub fn has_conversation(home: &paths::Home) -> bool {
    use std::io::BufRead;
    session_files(home, home.dir(), None).iter().any(|path| {
        File::open(path).ok().is_some_and(|file| {
            std::io::BufReader::new(file).lines().map_while(Result::ok).any(|line| {
                serde_json::from_str::<Value>(&line).is_ok_and(|v| {
                    v["type"] == "message" && matches!(v["message"]["role"].as_str(), Some("user" | "assistant"))
                })
            })
        })
    })
}

/// Rank by last write across all requested directories before opening any transcript. Live sessions never need
/// a second read, and a titled session needs neither its first prompt nor its PRs.
pub fn list_recent_mobile(dirs: &[PathBuf], live: &HashSet<String>, limit: usize) -> Vec<SessionInfo> {
    let home = paths::Home::from_env();
    let folders: HashSet<_> = dirs.iter().map(|dir| home.session_dir(dir)).collect();
    let files = folders.iter().flat_map(|d| jsonl_files(d)).filter(|p| !live.contains(&id_of(p))).filter_map(|p| {
        let modified = p.metadata().ok()?.modified().ok()?;
        Some((modified, p))
    });
    newest_first(files)
        .filter_map(|(modified, path)| {
            let f = std::io::BufReader::new(File::open(&path).ok()?);
            let Header { title, first_prompt, cwd } = read_fields(f, Fields::MobileRecent)?;
            if !dirs.contains(cwd.as_ref()?) {
                return None;
            }
            Some(SessionInfo { path, title, first_prompt, modified, cwd, prs: Default::default() })
        })
        .take(limit)
        .collect()
}

/// Newest first, ties by path. A heap, so a caller that stops early does not pay for a full sort.
fn newest_first(
    files: impl Iterator<Item = (std::time::SystemTime, PathBuf)>,
) -> impl Iterator<Item = (std::time::SystemTime, PathBuf)> {
    let mut heap: BinaryHeap<_> = files.map(|(modified, path)| (modified, std::cmp::Reverse(path))).collect();
    std::iter::from_fn(move || heap.pop().map(|(modified, std::cmp::Reverse(path))| (modified, path)))
}

fn recent(
    mut files: Vec<PathBuf>,
    only_cwd: Option<&Path>,
    limit: usize,
    read: impl FnMut(PathBuf) -> Option<SessionInfo>,
) -> Vec<SessionInfo> {
    files.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    files
        .into_iter()
        .filter_map(read)
        .filter(|s| only_cwd.is_none_or(|w| s.cwd.as_deref() == Some(w)))
        .take(limit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::file::SessionFile;
    use mu_testutil::home;

    #[test]
    fn a_session_file_name_is_one_plain_jsonl_component() {
        assert!(valid_file_name("2026-11-14T10-00-00-000Z_0192abcd-ef.jsonl"));
        for bad in ["", ".jsonl", ".hidden.jsonl", "a.txt", "a/b.jsonl", "../a.jsonl", "a b.jsonl", "a\\b.jsonl"] {
            assert!(!valid_file_name(bad), "{bad}");
        }
    }

    #[test]
    fn id_validation_and_lookup() {
        assert!(valid_id("0198-abc"));
        for bad in ["", ".", "..", "a/b", "a.b", "a_b", "a b"] {
            assert!(!valid_id(bad), "{bad:?}");
        }
        home();
        let cwd = Path::new("/opt/find");
        let a = SessionFile::create(cwd, None).unwrap();
        let id = id_of(&a.path);
        assert_eq!(find(cwd, Path::new(&id)).unwrap(), a.path);
        assert!(find(cwd, Path::new("")).is_err());
        assert!(find(cwd, Path::new("..")).is_err());
        assert!(find(cwd, Path::new(&a.path.parent().unwrap().to_path_buf())).is_err(), "a directory is not a session");
        assert_eq!(find(cwd, &a.path).unwrap(), a.path);
        // Two sessions sharing a prefix are ambiguous.
        let b = SessionFile::create(cwd, None).unwrap();
        let (ia, ib) = (id_of(&a.path), id_of(&b.path));
        let common = ia.chars().zip(ib.chars()).take_while(|(x, y)| x == y).count();
        if common > 0 {
            let e = find_id(cwd, &ia[..common]).unwrap_err();
            assert!(matches!(e, FindError::Ambiguous { .. }), "{e}");
        }
    }

    #[test]
    fn latest_skips_newer_files_that_are_empty_or_headerless() {
        home();
        let cwd = Path::new("/opt/latest-empty");
        let mut s = SessionFile::create(cwd, None).unwrap();
        s.message(&Message::user("hello"));
        let dir = s.path.parent().unwrap().to_path_buf();
        std::fs::write(dir.join("9999_empty.jsonl"), "").unwrap();
        std::fs::write(dir.join("9998_torn.jsonl"), "{\"type\":\"sess").unwrap();
        assert_eq!(latest_for(cwd), Some(s.path.clone()));
    }

    #[test]
    fn a_switch_is_recorded_and_the_session_stays_listed_where_it_was_made() {
        home();
        let (a, b) = (Path::new("/opt/switch-a"), Path::new("/opt/switch-b"));
        let mut s = SessionFile::create(a, None).unwrap();
        s.message(&Message::user("hello"));
        assert_eq!(last_cwd(&s.path), None);
        s.record_cwd(b);
        s.message(&Message::user("again"));
        s.record_cwd(Path::new("/opt/switch-c"));
        assert_eq!(last_cwd(&s.path).as_deref(), Some(Path::new("/opt/switch-c")));
        assert_eq!(header_cwd(&s.path).as_deref(), Some(a));
        let path = s.path.clone();
        assert_eq!(list_recent(a, Some(a), 10).iter().filter(|i| i.path == path).count(), 1);
        assert!(list_recent(b, Some(b), 10).iter().all(|i| i.path != path));
        // The entry is tolerated on load and does not become a message.
        let loaded = crate::session::format::load(&path).unwrap();
        assert_eq!(loaded.messages.len(), 2);
        // A reopened session keeps appending after it.
        drop(s);
        let mut s = SessionFile::open_append(&path).unwrap();
        s.record_cwd(b);
        assert_eq!(last_cwd(&path).as_deref(), Some(b));
    }

    #[test]
    fn a_switch_on_a_rewound_branch_is_not_where_the_session_last_worked() {
        home();
        let (a, b) = (Path::new("/opt/rewind-a"), Path::new("/opt/rewind-b"));
        let mut s = SessionFile::create(a, None).unwrap();
        let first = s.message(&Message::user("hello")).unwrap();
        s.record_cwd(b);
        s.message(&Message::user("in b"));
        assert_eq!(last_cwd(&s.path).as_deref(), Some(b));
        s.rewind_after(&first).unwrap();
        assert_eq!(last_cwd(&s.path), None);
    }

    #[test]
    fn recent_skips_subagents_before_the_limit_but_keeps_forks() {
        let tmp = mu_testutil::tmp();
        let home = paths::Home::at(tmp.path());
        let cwd = Path::new("/opt/recent");
        let dir = home.session_dir(cwd);
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.join("1_root.jsonl");
        let fork = dir.join("2_fork.jsonl");
        let child = dir.join("3_child.jsonl");
        let header = serde_json::json!({"type": "session", "cwd": cwd});
        std::fs::write(&root, header.to_string()).unwrap();
        for (path, key) in [(&fork, "forkedFrom"), (&child, "parentSession")] {
            let mut session = header.clone();
            session[key] = serde_json::json!(root);
            std::fs::write(path, session.to_string()).unwrap();
        }
        for scope in [Some(cwd), None] {
            let rows = list_recent_in(&home, cwd, scope, 2);
            assert_eq!(rows.iter().map(|s| &s.path).collect::<Vec<_>>(), [&fork, &root]);
        }
        assert_eq!(header_cwd(&child).as_deref(), Some(cwd));
    }

    #[test]
    fn an_empty_title_slot_does_not_resurrect_a_previous_title() {
        use crate::session::format::TitleSource;
        home();
        let mut session = SessionFile::create(Path::new("/opt/untitled"), None).unwrap();
        session.message(&Message::user("hello"));
        session.set_title("old", TitleSource::User);
        session.set_title("", TitleSource::User);
        let row = info(&session.path).unwrap();
        assert_eq!(row.first_prompt, "hello");
        assert_eq!(row.title, None);
    }

    #[test]
    fn listings_stop_reading_as_soon_as_the_row_has_a_name() {
        let header = "{\"type\":\"session\",\"cwd\":\"/work\"}\n";
        let prompt = format!("{}\n", serde_json::json!({"type":"message", "message": Message::user("hello")}));
        for (fields, title, rest) in [
            (Fields::LiveTitle, "named", format!("{header}{prompt}transcript")),
            (Fields::MobileRecent, "named", format!("{prompt}transcript")),
            (Fields::DesktopRecent, "named", format!("{prompt}transcript")),
            (Fields::MobileRecent, "", "transcript".into()),
        ] {
            let slot = crate::session::format::title_slot(title, None);
            let data = format!("{slot}{header}{prompt}transcript");
            let mut reader = data.as_bytes();
            read_fields(&mut reader, fields).unwrap();
            assert_eq!(reader, rest.as_bytes());
        }
    }

    #[test]
    fn a_mobile_listing_carries_only_what_names_a_row() {
        use crate::session::format::TitleSource;
        home();
        let cwd = Path::new("/opt/mobile-recent");
        let mut untitled = SessionFile::create(cwd, None).unwrap();
        untitled.message(&Message::user("first words"));
        let mut titled = SessionFile::create(cwd, None).unwrap();
        titled.message(&Message::user("not needed"));
        titled.set_title("A title", TitleSource::User);
        let repo = mu_base::prlink::GithubRepo { host: "github.com".into(), owner: "o".into(), name: "n".into() };
        crate::session::prs::set_repo(&titled.path, Some(repo)).unwrap();

        let dirs = [cwd.to_path_buf()];
        let desktop = list_recent_rows_in(&paths::Home::from_env(), cwd, 100, &HashSet::new(), &[]);
        let named = desktop.iter().find(|s| s.path == titled.path).unwrap();
        assert_eq!(named.title.as_deref(), Some("A title"));
        assert!(named.first_prompt.is_empty() && named.prs == Default::default());
        let rows = list_recent_mobile(&dirs, &HashSet::new(), 10);
        let got: Vec<_> = rows.iter().map(|s| (&s.path, s.title.as_deref(), s.first_prompt.as_str())).collect();
        assert!(got.contains(&(&titled.path, Some("A title"), "")));
        assert!(got.contains(&(&untitled.path, None, "first words")));
        assert!(rows.iter().all(|s| s.prs == Default::default() && s.cwd.as_deref() == Some(cwd)));
        let live = HashSet::from([id_of(&titled.path)]);
        assert_eq!(list_recent_mobile(&dirs, &live, 1)[0].path, untitled.path);
    }

    #[test]
    fn newest_first_orders_by_time_then_path() {
        let at = |secs| std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
        let file = |secs, name: &str| (at(secs), PathBuf::from(name));
        let files = [file(1, "old"), file(3, "b"), file(2, "mid"), file(3, "a")];
        let got: Vec<_> = newest_first(files.into_iter()).collect();
        assert_eq!(got, [file(3, "a"), file(3, "b"), file(2, "mid"), file(1, "old")]);
    }

    #[test]
    fn each_desktop_row_takes_its_own_cached_entry() {
        let tmp = mu_testutil::tmp();
        let home = paths::Home::at(tmp.path());
        let cwd = Path::new("/opt/cached");
        let dir = home.session_dir(cwd);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["1_a.jsonl", "2_b.jsonl", "3_c.jsonl"] {
            std::fs::write(dir.join(name), "{\"type\":\"session\"}\n").unwrap();
        }
        let mut cached = list_recent_rows_in(&home, cwd, 10, &HashSet::new(), &[]);
        for row in &mut cached {
            row.title = Some(id_of(&row.path));
        }
        cached.reverse();
        let rows = list_recent_rows_in(&home, cwd, 10, &HashSet::new(), &cached);
        assert_eq!(rows.iter().map(|r| r.title.as_deref().unwrap()).collect::<Vec<_>>(), ["c", "b", "a"]);
    }

    #[test]
    fn list_recent_reads_only_what_it_returns() {
        let tmp = mu_testutil::tmp();
        let home = paths::Home::at(tmp.path());
        let cwd = Path::new("/opt/recent");
        let dir = home.session_dir(cwd);
        std::fs::create_dir_all(&dir).unwrap();
        let header = serde_json::json!({"type": "session", "cwd": cwd});
        let made: Vec<PathBuf> = (1..=4)
            .map(|day| {
                let path = dir.join(format!("2026-01-0{day}T00-00-00-000Z_{day}.jsonl"));
                std::fs::write(&path, format!("{header}\n")).unwrap();
                path
            })
            .collect();
        let mut reads = 0;
        let got = recent(made.clone(), Some(cwd), 3, |path| {
            reads += 1;
            read_info(path)
        });
        assert_eq!(reads, 3);
        // Newest first, by file name.
        assert_eq!(got.iter().map(|s| &s.path).collect::<Vec<_>>(), [&made[3], &made[2], &made[1]]);
        assert_eq!(got[0].cwd.as_deref(), Some(cwd));
        assert!(list_recent_in(&home, cwd, Some(Path::new("/opt/other")), 3).is_empty());
        assert_eq!(list_recent_in(&home, cwd, None, 100).len(), 4);
        let live = HashSet::from([id_of(&made[3])]);
        let mut cached = list_recent_rows_in(&home, cwd, 1, &live, &[]);
        assert_eq!(cached[0].path, made[2], "live files do not consume the history budget");
        cached[0].title = Some("cached".into());
        assert_eq!(list_recent_rows_in(&home, cwd, 1, &live, &cached)[0].title.as_deref(), Some("cached"));
        cached[0].modified = std::time::UNIX_EPOCH;
        assert_eq!(list_recent_rows_in(&home, cwd, 1, &live, &cached)[0].title, None);
    }
}
