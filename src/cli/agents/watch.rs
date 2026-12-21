//! The desktop's profile-scoped listing. Subscribe before reading each directory's data.

use mu_base::prlink::PrMeta;
use mu_session::session::{list, owner, prs};
use notify::event::{AccessKind, AccessMode, MetadataKind, ModifyKind};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const COALESCE: Duration = Duration::from_millis(40);
// An owner may die without changing its record's directory entry or contents.
const REPAIR: Duration = Duration::from_secs(30);
const MAX_PATHS: usize = 1024;

#[derive(Default)]
struct Pending {
    paths: HashSet<PathBuf>,
    rescan: bool,
    refresh: bool,
    eof: bool,
}

#[derive(Default)]
struct Inbox(Mutex<Pending>, Condvar);

impl Inbox {
    fn event(&self, event: notify::Result<Event>) {
        let event = event.ok();
        if let Some(event) = &event
            && !event.need_rescan()
            && match event.kind {
                EventKind::Access(kind) => kind != AccessKind::Close(AccessMode::Write),
                EventKind::Modify(ModifyKind::Metadata(MetadataKind::AccessTime)) => true,
                _ => false,
            }
        {
            return;
        }
        let mut p = self.0.lock().expect("agent watch inbox");
        if p.rescan {
            return;
        }
        if let Some(event) = event.filter(|e| !e.need_rescan() && !e.paths.is_empty())
            && event.paths.len().saturating_add(p.paths.len()) <= MAX_PATHS
        {
            p.paths.extend(event.paths);
        } else {
            p.paths.clear();
            p.rescan = true;
        }
        self.1.notify_one();
    }

    fn stdin(&self, mut input: impl Read) {
        let cmd = b"refresh";
        let mut pos = 0;
        let mut buf = [0; 1024];
        loop {
            let n = match input.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            for b in &buf[..n] {
                if *b == b'\n' {
                    if pos == cmd.len() {
                        let mut p = self.0.lock().expect("agent watch inbox");
                        p.refresh = true;
                        self.1.notify_one();
                    }
                    pos = 0;
                } else if cmd.get(pos) == Some(b) {
                    pos += 1;
                } else {
                    pos = cmd.len() + 1;
                }
            }
        }
        self.0.lock().expect("agent watch inbox").eof = true;
        self.1.notify_one();
    }

    fn next(&self, repair_at: Instant) -> Pending {
        let mut p = self.0.lock().expect("agent watch inbox");
        let mut batch_at = repair_at;
        loop {
            let now = Instant::now();
            if p.eof || p.refresh || p.rescan || now >= batch_at {
                return Pending {
                    paths: std::mem::take(&mut p.paths),
                    rescan: std::mem::take(&mut p.rescan),
                    refresh: std::mem::take(&mut p.refresh),
                    eof: p.eof,
                };
            }
            if !p.paths.is_empty() {
                batch_at = batch_at.min(now + COALESCE);
            }
            let (pending, _) =
                self.1.wait_timeout(p, batch_at.saturating_duration_since(now)).expect("agent watch inbox");
            p = pending;
        }
    }
}

#[derive(Default)]
struct Directories {
    watcher: Option<RecommendedWatcher>,
    armed: HashMap<PathBuf, (u64, u64)>,
    modified: bool,
}

impl Directories {
    fn connect(&mut self, inbox: &Arc<Inbox>, reset: bool) {
        if reset || self.watcher.is_none() {
            self.watcher = None;
            self.armed.clear();
            let inbox = Arc::clone(inbox);
            self.watcher = notify::recommended_watcher(move |ev| inbox.event(ev)).ok();
        }
    }

    fn arm(&mut self, dir: &Path) -> Option<PathBuf> {
        self.watcher.as_ref()?;
        // If the directory is absent, subscribe to an ancestor and check again to close the creation race.
        if self.arm_existing(dir) {
            return Some(dir.into());
        }
        let covering = self.arm(dir.parent()?)?;
        if self.arm_existing(dir) { Some(dir.into()) } else { Some(covering) }
    }

    fn arm_existing(&mut self, dir: &Path) -> bool {
        let Some(m) = fs::metadata(dir).ok().filter(fs::Metadata::is_dir) else { return false };
        let inode = (m.dev(), m.ino());
        if self.armed.get(dir) == Some(&inode) {
            return true;
        }
        let Some(watcher) = &mut self.watcher else { return false };
        if self.armed.remove(dir).is_some() {
            let _ = watcher.unwatch(dir);
            self.modified = true;
        }
        if self.armed.len() >= max_watches() || watcher.watch(dir, RecursiveMode::NonRecursive).is_err() {
            return false;
        }
        self.modified = true;
        self.armed.insert(dir.into(), inode);
        true
    }

    fn retain(&mut self, run: Option<&Path>, entries: &BTreeMap<String, Entry>) {
        let needed: HashSet<_> = run.into_iter().chain(entries.values().filter_map(|s| s.armed.as_deref())).collect();
        self.armed.retain(|dir, _| {
            if needed.contains(dir.as_path()) {
                return true;
            }
            if let Some(watcher) = &mut self.watcher {
                let _ = watcher.unwatch(dir);
                self.modified = true;
            }
            false
        });
    }
}

fn max_watches() -> usize {
    #[cfg(target_os = "macos")]
    {
        let mut limit = std::mem::MaybeUninit::<libc::rlimit>::uninit();
        // SAFETY: getrlimit initializes the structure on success.
        if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, limit.as_mut_ptr()) } == 0 {
            // FSEvents consumes descriptors per path and cannot use the entire process limit.
            return (unsafe { limit.assume_init() }.rlim_cur as usize / 12).min(1024);
        }
        16
    }
    #[cfg(not(target_os = "macos"))]
    {
        1024
    }
}

#[derive(PartialEq, Eq)]
struct Stamp {
    inode: (u64, u64),
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

fn stamp(path: &Path) -> Option<Stamp> {
    let m = fs::metadata(path).ok().filter(fs::Metadata::is_file)?;
    Some(Stamp {
        inode: (m.dev(), m.ino()),
        len: m.len(),
        modified: (m.mtime(), m.mtime_nsec()),
        changed: (m.ctime(), m.ctime_nsec()),
    })
}

struct Entry {
    agent: owner::LiveAgent,
    armed: Option<PathBuf>,
    title: Option<String>,
    title_stamp: Option<Stamp>,
    first_prompt: Option<String>,
    pr_path: PathBuf,
    pr_meta: PrMeta,
    pr_stamp: Option<Stamp>,
    row: Option<Value>,
}

impl Entry {
    fn new(agent: owner::LiveAgent) -> Self {
        let pr_path = prs::meta_path(&agent.0.path);
        Self {
            agent,
            armed: None,
            title: None,
            title_stamp: None,
            first_prompt: None,
            pr_path,
            pr_meta: PrMeta::default(),
            pr_stamp: None,
            row: None,
        }
    }
}

#[derive(Default)]
struct Changed {
    record: bool,
    directory: bool,
    prs: bool,
}

struct Discovery {
    remote: bool,
    run: PathBuf,
    armed: Option<PathBuf>,
    dirs: Directories,
    entries: BTreeMap<String, Entry>,
}

impl Discovery {
    fn reconcile(&mut self, paths: &HashSet<PathBuf>, full: bool, reset: bool) -> io::Result<Value> {
        let full = full || paths.iter().any(|path| self.run.starts_with(path));
        let mut changed: BTreeMap<String, Changed> = BTreeMap::new();
        if full {
            self.armed = self.dirs.arm(&self.run);
            for id in self.entries.keys() {
                changed.insert(id.clone(), Changed { record: true, ..Changed::default() });
            }
            match fs::read_dir(&self.run) {
                Ok(dir) => {
                    for entry in dir {
                        if let Some(id) = record_id(&entry?.path()) {
                            changed.entry(id.into()).or_default().record = true;
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        } else {
            for path in paths {
                if path.parent() == Some(self.run.as_path())
                    && let Some(id) = record_id(path)
                {
                    changed.entry(id.into()).or_default().record = true;
                }
            }
            for (id, entry) in &self.entries {
                let session = &entry.agent.0.path;
                let directory = session.ancestors().skip(1).any(|dir| paths.contains(dir));
                let prs = !self.remote && paths.contains(&entry.pr_path);
                if directory || paths.contains(session) || prs {
                    let change = changed.entry(id.clone()).or_default();
                    change.directory = directory;
                    change.prs = prs;
                }
            }
        }

        let mut upsert = Vec::new();
        let mut removed = Vec::new();
        for (id, change) in changed {
            let mut entry = self.entries.remove(&id);
            let previous = entry.as_mut().and_then(|e| e.row.take());
            let mut read_all = full || change.directory;
            if change.record {
                let record = self.run.join(format!("{id}.json"));
                entry = owner::live_agent_record(&record).filter(|a| list::id_of(&a.0.path) == id).map(|agent| {
                    if let Some(mut e) = entry.filter(|e| e.agent.0.path == agent.0.path) {
                        e.agent = agent;
                        e
                    } else {
                        read_all = true;
                        Entry::new(agent)
                    }
                });
            }
            if let Some(mut entry) = entry {
                let (s, owner, build) = &entry.agent;
                if read_all {
                    entry.armed = s.path.parent().and_then(|dir| self.dirs.arm(dir));
                }
                let title_stamp = stamp(&s.path);
                if entry.title_stamp != title_stamp {
                    entry.title = list::live_title(&s.path, false);
                    if entry.title_stamp.as_ref().is_some_and(|old| {
                        title_stamp.as_ref().is_none_or(|now| old.inode != now.inode || old.len > now.len)
                    }) {
                        entry.first_prompt = None;
                    }
                    if !self.remote && entry.title.is_none() && entry.first_prompt.is_none() {
                        entry.first_prompt = list::live_first_prompt(&s.path);
                    }
                }
                if !self.remote && (read_all || change.prs) {
                    let pr_stamp = stamp(&entry.pr_path);
                    if entry.pr_stamp != pr_stamp {
                        entry.pr_meta = prs::read(&s.path);
                    }
                    entry.pr_stamp = pr_stamp;
                }
                if let Some(stamp) = &title_stamp {
                    let (started, mut row) = super::row_of(
                        s,
                        entry.title.clone(),
                        owner.clone(),
                        build.as_ref(),
                        env!("MU_VERSION"),
                        &entry.pr_meta,
                    );
                    if self.remote {
                        if let Some(fields) = row.as_object_mut() {
                            for key in ["owner", "repo", "prs", "wire", "min_wire"] {
                                fields.remove(key);
                            }
                        }
                    } else {
                        if let Some(fields) = row.as_object_mut() {
                            for key in ["kind", "version", "stale", "wire", "min_wire"] {
                                fields.remove(key);
                            }
                        }
                        row["modified"] = json!(stamp.modified.0);
                        if entry.title.is_none() {
                            row["first_prompt"] = json!(entry.first_prompt);
                        }
                    }
                    if previous.as_ref() != Some(&row) {
                        upsert.push((started, row.clone()));
                    }
                    entry.row = Some(row);
                }
                if previous.is_some() && entry.row.is_none() {
                    removed.push(id.clone());
                }
                entry.title_stamp = title_stamp;
                self.entries.insert(id, entry);
            } else if previous.is_some() {
                removed.push(id);
            }
        }
        self.dirs.retain(self.armed.as_deref(), &self.entries);
        upsert.sort_by_key(|(started, _)| *started);
        let upsert: Vec<_> = upsert.into_iter().map(|(_, row)| row).collect();
        Ok(json!({ "reset": reset, "upsert": upsert, "removed": removed }))
    }
}

fn record_id(path: &Path) -> Option<&str> {
    path.file_name()?.to_str()?.strip_suffix(".json").filter(|id| list::valid_id(id))
}

// A backend can report a canonical path (e.g. /private/var on macOS), even for a missing run directory.
fn canonical_if_possible(path: PathBuf) -> PathBuf {
    fs::canonicalize(&path)
        .ok()
        .or_else(|| Some(canonical_if_possible(path.parent()?.into()).join(path.file_name()?)))
        .unwrap_or(path)
}

fn send(out: &mut impl Write, frame: &Value) -> io::Result<()> {
    writeln!(out, "{frame}")?;
    out.flush()
}

fn stream(remote: bool) -> io::Result<()> {
    let run = canonical_if_possible(std::path::absolute(mu_common::paths::profile_home().join("run"))?);
    let inbox = Arc::new(Inbox::default());
    let input = Arc::clone(&inbox);
    std::thread::Builder::new().name("mu-agent-list-input".into()).spawn(move || input.stdin(io::stdin().lock()))?;
    let mut discovery = Discovery { remote, run, armed: None, dirs: Directories::default(), entries: BTreeMap::new() };
    discovery.dirs.connect(&inbox, false);
    let mut out = io::stdout().lock();
    send(&mut out, &discovery.reconcile(&HashSet::new(), true, true)?)?;
    let mut repair_at = Instant::now() + REPAIR;
    loop {
        // notify's FSEvents backend restarts its stream on path changes without replaying queued events.
        let reconfigured = std::mem::take(&mut discovery.dirs.modified) && cfg!(target_os = "macos");
        let pending = inbox.next(if reconfigured { Instant::now() } else { repair_at });
        if pending.eof && !pending.refresh {
            return Ok(());
        }
        let full = reconfigured || pending.rescan || pending.refresh || Instant::now() >= repair_at;
        if full {
            discovery.dirs.connect(&inbox, pending.rescan);
            repair_at = Instant::now() + REPAIR;
        }
        let mut frame = discovery.reconcile(&pending.paths, full, false)?;
        if pending.refresh {
            frame["refresh"] = Value::Bool(true);
        }
        if pending.refresh
            || frame["upsert"].as_array().is_some_and(|v| !v.is_empty())
            || frame["removed"].as_array().is_some_and(|v| !v.is_empty())
        {
            send(&mut out, &frame)?;
        }
        if pending.eof {
            return Ok(());
        }
    }
}

pub(super) fn run(remote: bool) -> anyhow::Result<i32> {
    match stream(remote) {
        Ok(()) => Ok(0),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(0),
        Err(e) => Err(e.into()),
    }
}
