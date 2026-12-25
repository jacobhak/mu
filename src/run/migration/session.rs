//! The portable part of a stopped session. Workspace transfer is separate.

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use mu_base::lifecycle::Record;
use mu_base::{image, process::try_flock};
use mu_common::{fs::create_private_dir, paths::Home, sealed};
use mu_session::session::lifecycle::{Store, Writer};
use mu_session::session::{format, list, prs};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, DirBuilder, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_PAYLOAD: usize = 96 * 1024 * 1024;
const MAX_ENTRIES: usize = 16_384;
const ROOTS: [&str; 2] = ["local", "artifacts"];

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bundle {
    version: u8,
    name: String,
    transcript: String,
    prs: Option<String>,
    // Active or Archived, which moves with the conversation.
    record: Option<Record>,
    // Paths include their allowlisted root, without the session id. None is a directory.
    entries: BTreeMap<String, Option<String>>,
    blobs: BTreeMap<String, String>,
}

fn optional_meta(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("inspect {}", path.display())),
    }
}

fn directory(path: &Path) -> Result<bool> {
    match optional_meta(path)? {
        Some(m) => {
            ensure!(m.is_dir(), "not a real directory: {}", path.display());
            Ok(true)
        }
        None => Ok(false),
    }
}

fn mkdir(path: &Path) -> Result<()> {
    DirBuilder::new().mode(0o700).create(path).with_context(|| format!("create {}", path.display()))
}

fn private_dir(path: &Path) -> Result<()> {
    if !directory(path)? {
        create_private_dir(path).with_context(|| format!("create {}", path.display()))?;
    }
    Ok(())
}

fn check_profile(home: &Home, id: &str) -> Result<PathBuf> {
    ensure!(id.len() <= 128 && list::valid_id(id), "invalid session id");
    let profile = home.profile_home();
    if directory(&profile)? && directory(&profile.join("keys"))? {
        ensure!(optional_meta(&profile.join("keys/state.key"))?.is_none(), "cannot move sessions with encrypted state");
    }
    Ok(profile)
}

fn name_matches(name: &str, id: &str) -> bool {
    list::valid_file_name(name)
        && name
            .strip_suffix(".jsonl")
            .and_then(|s| s.rsplit_once('_'))
            .is_some_and(|(ts, sid)| !ts.is_empty() && sid == id)
}

fn find(profile: &Path, id: &str) -> Result<Option<PathBuf>> {
    let root = profile.join("sessions");
    if !directory(&root)? {
        return Ok(None);
    }
    let mut found = None;
    for bucket in fs::read_dir(root)? {
        let bucket = bucket?;
        if !bucket.file_type()?.is_dir() {
            continue;
        }
        for entry in fs::read_dir(bucket.path())? {
            let entry = entry?;
            if entry.file_name().to_str().is_some_and(|n| name_matches(n, id)) {
                ensure!(found.is_none(), "more than one session matches full id {id}");
                found = Some(entry.path());
            }
        }
    }
    Ok(found)
}

fn regular_file(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .with_context(|| format!("open {}", path.display()))?;
    let meta = file.metadata()?;
    ensure!(meta.is_file() && meta.nlink() == 1, "not a single regular file: {}", path.display());
    Ok(file)
}

struct SessionLock(File);

impl Drop for SessionLock {
    fn drop(&mut self) {
        // A forked child can keep this file description alive until exec.
        let _ = try_flock(&self.0, libc::LOCK_UN);
    }
}

fn stopped(profile: &Path, id: &str) -> Result<(PathBuf, SessionLock)> {
    let path = find(profile, id)?.with_context(|| format!("session {id} not found (use its full id)"))?;
    let file = regular_file(&path)?;
    try_flock(&file, libc::LOCK_EX).with_context(|| format!("session {id} must be stopped before moving it"))?;
    let lock = SessionLock(file);
    let meta = lock.0.metadata()?;
    ensure!(optional_meta(&path)?.is_some_and(|m| m.ino() == meta.ino() && m.dev() == meta.dev()), "session moved");
    Ok((path, lock))
}

fn budget(left: &mut usize, bytes: &[u8]) -> Result<()> {
    *left = left.checked_sub(bytes.len()).context("session exceeds migration size limit")?;
    ensure!(!sealed::is_sealed(bytes), "cannot move sealed session data");
    Ok(())
}

fn read(file: &File, left: &mut usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(*left as u64 + 1).read_to_end(&mut bytes)?;
    budget(left, &bytes)?;
    Ok(bytes)
}

fn decode(text: &str, left: &mut usize) -> Result<Vec<u8>> {
    let bytes = STANDARD.decode(text).context("invalid session data encoding")?;
    budget(left, &bytes)?;
    Ok(bytes)
}

fn cwd_text(path: &Path) -> Result<&str> {
    let s = path.to_str().context("session working directory is not UTF-8")?;
    ensure!(path.is_absolute() && !s.contains('\0'), "invalid session working directory");
    Ok(s)
}

pub(super) fn hash(bytes: &[u8]) -> String {
    use std::fmt::Write;
    Sha256::digest(bytes).iter().fold(String::with_capacity(64), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

fn valid_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn refs(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Array(values) => values.iter().for_each(|v| refs(v, out)),
        Value::Object(fields) => {
            if matches!(v["kind"].as_str(), Some("image" | "document"))
                && let Some(h) = v["blob"].as_str().filter(|h| valid_hash(h))
            {
                out.insert(h.to_string());
            }
            fields.values().for_each(|v| refs(v, out));
        }
        Value::String(s) => {
            if let Some(h) = image::blob_hash(s) {
                out.insert(h.to_string());
            }
        }
        _ => {}
    }
}

// Preserve original bytes outside the resume metadata, including the fixed-width title slot.
fn transcript(data: &[u8], id: &str, dest: Option<&Path>) -> Result<(PathBuf, Vec<u8>, BTreeSet<String>)> {
    let dest = dest.map(cwd_text).transpose()?;
    let mut cwd = None;
    let mut rebased = Vec::new();
    let mut blobs = BTreeSet::new();
    for (i, line) in data.split_inclusive(|&b| b == b'\n').enumerate() {
        let mut changed = false;
        if !line.iter().all(u8::is_ascii_whitespace) {
            let mut v: Value = match serde_json::from_slice(line) {
                Ok(v) => v,
                // The native reader also accepts a torn fixed-size title slot.
                Err(_) if i == 0 && line.len() == 256 && line.ends_with(b"\n") => {
                    if dest.is_some() {
                        rebased.extend_from_slice(line);
                    }
                    continue;
                }
                Err(e) => return Err(e).with_context(|| format!("invalid transcript at line {}", i + 1)),
            };
            ensure!(v.is_object(), "invalid transcript entry at line {}", i + 1);
            if v["type"] == "session" {
                ensure!(cwd.is_none() && v["version"] == 3 && v["id"] == id, "session header does not match id {id}");
                ensure!(v["mirrored"].is_null() || v["mirrored"] == false, "cannot move a mirrored session");
                let old = PathBuf::from(v["cwd"].as_str().context("session has no working directory")?);
                cwd_text(&old)?;
                cwd = Some(old);
                if let Some(d) = dest {
                    v["cwd"] = Value::from(d);
                    if let Some(fields) = v.as_object_mut() {
                        // Ancestry paths belong to the source host.
                        fields.remove("parentSession");
                        fields.remove("forkedFrom");
                    }
                    changed = true;
                }
            } else if cwd.is_none() {
                ensure!(i == 0 && v["type"] == "title", "missing session header");
            } else if let Some(d) = dest
                && v["type"] == "custom"
                && v["customType"] == "cwd_change"
            {
                ensure!(v["data"].is_object(), "invalid cwd change");
                // Only the active workspace is transferred. Older branches must not resume on source paths.
                v["data"]["cwd"] = Value::from(d);
                changed = true;
            }
            refs(&v, &mut blobs);
            if changed {
                serde_json::to_writer(&mut rebased, &v)?;
                rebased.push(b'\n');
            }
        }
        if dest.is_some() && !changed {
            rebased.extend_from_slice(line);
        }
    }
    Ok((cwd.context("missing session header")?, rebased, blobs))
}

fn entry_path(key: &str) -> Result<(&str, &str)> {
    ensure!(key.len() <= 4096 && key.split('/').count() <= 65, "session path too long or deep");
    ensure!(
        key.split('/').all(|c| !c.is_empty() && c != "." && c != ".." && !c.contains(['\\', '\0'])),
        "invalid session data path"
    );
    let (root, rest) = key.split_once('/').unwrap_or((key, ""));
    ensure!(ROOTS.contains(&root), "unexpected session data root");
    Ok((root, rest))
}

fn collect(path: &Path, key: String, entries: &mut BTreeMap<String, Option<String>>, left: &mut usize) -> Result<()> {
    entry_path(&key)?;
    ensure!(entries.len() < MAX_ENTRIES, "too many session files");
    if optional_meta(path)?.is_some_and(|m| m.is_dir()) {
        entries.insert(key.clone(), None);
        for e in fs::read_dir(path)? {
            let e = e?;
            let name = e.file_name();
            let name = name.to_str().context("session data file name is not UTF-8")?;
            collect(&e.path(), format!("{key}/{name}"), entries, left)?;
        }
    } else {
        entries.insert(key, Some(STANDARD.encode(read(&regular_file(path)?, left)?)));
    }
    Ok(())
}

fn snapshot(home: &Home, profile: &Path, id: &str, path: &Path, file: &File) -> Result<(PathBuf, Bundle)> {
    let mut left = MAX_BYTES;
    let data = read(file, &mut left)?;
    let (header_cwd, _, refs) = transcript(&data, id, None)?;
    let cwd = format::load(path)?.cwd.unwrap_or(header_cwd);
    cwd_text(&cwd)?;
    let mut bundle = Bundle {
        version: 1,
        name: path.file_name().and_then(|n| n.to_str()).context("invalid session file name")?.into(),
        transcript: STANDARD.encode(data),
        prs: None,
        record: Some(Store::new(home.clone()).load(path).context("cannot read the session state")?.0),
        entries: BTreeMap::new(),
        blobs: BTreeMap::new(),
    };
    let meta = prs::meta_path(path);
    if optional_meta(&meta)?.is_some() {
        bundle.prs = Some(STANDARD.encode(read(&regular_file(&meta)?, &mut left)?));
    }
    for root in ROOTS {
        let base = profile.join(root);
        let dir = base.join(id);
        if directory(&base)? && directory(&dir)? {
            collect(&dir, root.into(), &mut bundle.entries, &mut left)?;
        }
    }
    for h in refs {
        let path = image::blob_path_in(home, &h).with_context(|| format!("session blob {h} is missing"))?;
        ensure!(directory(path.parent().context("blob has no parent")?)?, "missing blob store");
        let bytes = read(&regular_file(&path)?, &mut left)?;
        ensure!(hash(&bytes) == h, "invalid content for session blob {h}");
        bundle.blobs.insert(h, STANDARD.encode(bytes));
    }
    Ok((cwd, bundle))
}

fn encode(bundle: &Bundle) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(bundle)?;
    ensure!(bytes.len() <= MAX_PAYLOAD, "session exceeds migration payload limit");
    Ok(bytes)
}

pub(super) fn export(home: &Home, id: &str) -> Result<(PathBuf, Vec<u8>, String)> {
    let profile = check_profile(home, id)?;
    // Before the lock below, which would otherwise make this look like a session in use.
    Store::new(home.clone()).initialize().context("cannot set up session state")?;
    let (path, session_lock) = stopped(&profile, id)?;
    let (cwd, bundle) = snapshot(home, &profile, id, &path, &session_lock.0)?;
    let bytes = encode(&bundle)?;
    let fingerprint = hash(&bytes);
    Ok((cwd, bytes, fingerprint))
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

// Publish only complete files and never replace an existing path, on both macOS and Linux.
fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
    publish_prepared(path, bytes, |_| Ok(()))
}

/// `prepare` sees the complete file, under its final name, before it is published; what it returns
/// (a lock on the file) is held until publication is done.
fn publish_prepared<T>(path: &Path, bytes: &[u8], prepare: impl FnOnce(&Path) -> Result<T>) -> Result<()> {
    let stage = path.with_file_name(format!(".move-{}", uuid::Uuid::new_v4()));
    mkdir(&stage)?;
    let staged_file = stage.join(path.file_name().context("published file has no name")?);
    let result = write_new(&staged_file, bytes).and_then(|()| {
        let held = prepare(&staged_file)?;
        fs::hard_link(&staged_file, path)
            .with_context(|| format!("publish {} without replacing it", path.display()))?;
        // Before the lock goes: a session file with a second link is refused by export.
        let _ = fs::remove_dir_all(&stage);
        drop(held);
        Ok(())
    });
    let _ = fs::remove_dir_all(stage);
    result
}

fn import_blob(store: &Path, blob: &str, bytes: &[u8]) -> Result<()> {
    let path = store.join(blob);
    if optional_meta(&path)?.is_none() {
        match publish(&path, bytes) {
            Ok(()) => return Ok(()),
            Err(e) if e.downcast_ref::<io::Error>().is_some_and(|e| e.kind() == io::ErrorKind::AlreadyExists) => {}
            Err(e) => return Err(e),
        }
    }
    let mut limit = bytes.len();
    let old = read(&regular_file(&path)?, &mut limit)?;
    ensure!(old == bytes, "existing blob {blob} does not match; not replacing it");
    Ok(())
}

pub(super) fn import(home: &Home, id: &str, cwd: &Path, data: &[u8]) -> Result<PathBuf> {
    let profile = check_profile(home, id)?;
    ensure!(cwd.is_dir(), "destination working directory does not exist");
    ensure!(data.len() <= MAX_PAYLOAD, "session exceeds migration payload limit");
    let bundle: Bundle = serde_json::from_slice(data).context("invalid session bundle")?;
    ensure!(bundle.version == 1 && name_matches(&bundle.name, id), "session bundle does not match id {id}");
    ensure!(bundle.entries.len() <= MAX_ENTRIES, "too many session files");
    let mut left = MAX_BYTES;
    let (_, transcript, refs) = transcript(&decode(&bundle.transcript, &mut left)?, id, Some(cwd))?;
    let prs = bundle.prs.as_deref().map(|s| decode(s, &mut left)).transpose()?;
    if let Some(meta) = &prs {
        let _: mu_base::prlink::PrMeta = serde_json::from_slice(meta).context("invalid session PR metadata")?;
    }
    let mut entries = Vec::with_capacity(bundle.entries.len());
    for (key, value) in &bundle.entries {
        let (root, rest) = entry_path(key)?;
        if let Some((parent, _)) = key.rsplit_once('/') {
            ensure!(matches!(bundle.entries.get(parent), Some(None)), "missing session data directory");
        } else {
            ensure!(value.is_none(), "session data root is not a directory");
        }
        entries.push((root, rest, value.as_deref().map(|s| decode(s, &mut left)).transpose()?));
    }
    ensure!(refs.iter().eq(bundle.blobs.keys()), "missing or unreferenced session blobs");
    let mut blobs = Vec::with_capacity(refs.len());
    for (h, text) in &bundle.blobs {
        let bytes = decode(text, &mut left)?;
        ensure!(hash(&bytes) == *h, "invalid content for session blob {h}");
        blobs.push((h, bytes));
    }
    private_dir(&profile)?;
    let lock_dir = profile.join("move-locks");
    private_dir(&lock_dir)?;
    let _lock = mu_common::fs::FileLock::exclusive(&lock_dir.join(id))?;
    ensure!(find(&profile, id)?.is_none(), "session {id} already exists on destination");
    for root in ROOTS {
        let base = profile.join(root);
        if directory(&base)? {
            ensure!(optional_meta(&base.join(id))?.is_none(), "destination already has {root} for session {id}");
        }
    }
    let dir = home.session_dir(cwd);
    private_dir(&profile.join("sessions"))?;
    private_dir(&dir)?;
    let path = dir.join(&bundle.name);
    let pr_path = prs::meta_path(&path);
    ensure!(optional_meta(&pr_path)?.is_none(), "destination already has PR metadata for session {id}");
    let mut created = Vec::new();
    let mut pr_written = false;
    let result: Result<()> = (|| {
        for (root, rest, bytes) in entries {
            let base = profile.join(root);
            let root = base.join(id);
            if rest.is_empty() {
                private_dir(&base)?;
                mkdir(&root)?;
                created.push(root);
            } else if let Some(bytes) = bytes {
                write_new(&root.join(rest), &bytes)?;
            } else {
                mkdir(&root.join(rest))?;
            }
        }
        if !blobs.is_empty() {
            let store = profile.join("blobs");
            private_dir(&store)?;
            for (blob, bytes) in blobs {
                import_blob(&store, blob, &bytes)?;
            }
        }
        if let Some(bytes) = prs {
            publish(&pr_path, &bytes)?;
            pr_written = true;
        }
        // The record goes first, so a crash never leaves the transcript with another membership, and
        // the lock keeps the published session ours until then. A record without a transcript is inert.
        publish_prepared(&path, &transcript, |staged| {
            let writer = Writer::dormant(staged).context("lock the imported session")?;
            if let Some(record) = &bundle.record {
                Store::new(home.clone()).write(&writer, record, None).context("write the session state")?;
            }
            Ok(writer)
        })
    })();
    if let Err(e) = result {
        for dir in created {
            let _ = fs::remove_dir_all(dir);
        }
        if pr_written {
            let _ = fs::remove_file(pr_path);
        }
        return Err(e).context("import session");
    }
    Ok(path)
}

pub(super) fn archive(home: &Home, id: &str, fingerprint: &str) -> Result<PathBuf> {
    let profile = check_profile(home, id)?;
    ensure!(valid_hash(fingerprint), "invalid session fingerprint");
    let lock_dir = profile.join("move-locks");
    private_dir(&lock_dir)?;
    let _lock = mu_common::fs::FileLock::exclusive(&lock_dir.join(id))?;
    let (path, session_lock) = stopped(&profile, id)?;
    let (_, bundle) = snapshot(home, &profile, id, &path, &session_lock.0)?;
    ensure!(hash(&encode(&bundle)?) == fingerprint, "source session changed since export; not archiving it");
    let base = profile.join("archived-sessions");
    private_dir(&base)?;
    let dir = base.join(format!("{id}-{}", uuid::Uuid::new_v4()));
    mkdir(&dir)?;
    let archived = dir.join(&bundle.name);
    let mut moved = Vec::new();
    let result = (|| {
        for root in ROOTS {
            if bundle.entries.contains_key(root) {
                let from = profile.join(root).join(id);
                let to = dir.join(root);
                fs::rename(&from, &to)?;
                moved.push((from, to));
            }
        }
        if bundle.prs.is_some() {
            let from = prs::meta_path(&path);
            let to = prs::meta_path(&archived);
            fs::rename(&from, &to)?;
            moved.push((from, to));
        }
        fs::rename(&path, &archived)
    })();
    if let Err(e) = result {
        for (from, to) in moved.into_iter().rev() {
            if let Err(restore) = fs::rename(&to, &from) {
                bail!(
                    "cannot archive session ({e}); restoring {} from {} failed: {restore}",
                    from.display(),
                    to.display()
                );
            }
        }
        let _ = fs::remove_dir(&dir);
        return Err(e).context("archive source session");
    }
    Ok(archived)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::symlink;

    const ID: &str = "0193dced-2800-7000-8000-0123456789ab";
    const NAME: &str = "2026-12-01T10-00-00-000Z_0193dced-2800-7000-8000-0123456789ab.jsonl";

    fn write(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn source(home: &Home) -> PathBuf {
        let cwd = home.dir().join("project");
        let path = home.session_dir(&cwd).join(NAME);
        write(&path, format!("{}\n", json!({"type":"session", "version":3, "id":ID, "cwd":cwd})).as_bytes());
        path
    }

    #[test]
    fn moves_the_active_cwd_and_session_contents_then_can_move_back() {
        let tmp = mu_testutil::tmp();
        let from = Home::at(tmp.path().join("from")).with_profile(Some("test".into()));
        let to = Home::at(tmp.path().join("to"));
        let file = source(&from);
        let active = from.dir().join("active");
        let image = hash(b"image bytes");
        let document = hash(b"document bytes");
        let mut original = fs::read_to_string(&file).unwrap();
        let message = json!({"type":"message", "id":"m", "parentId":null,
        "message":{"role":"user", "timestamp":0, "content":[
            {"type":"image", "data":format!("blob:sha256:{image}"), "mimeType":"image/png"},
            {"type":"text", "text":format!("Keep historical references to {}", active.display())}
        ]}});
        original.push_str(&format!(
            "{message}\n{}\n{}\n",
            json!({"type":"custom", "id":"c", "parentId":"m", "customType":"cwd_change", "data":{"cwd":active}}),
            json!({"type":"custom", "id":"a", "parentId":"c", "customType":"artifact", "data":{
                "kind":"document", "target":"story.txt", "blob":document, "bytes":14
            }})
        ));
        write(&file, original.as_bytes());
        let profile = from.profile_home();
        write(&profile.join("blobs").join(&image), b"image bytes");
        write(&profile.join("blobs").join(&document), b"document bytes");
        write(&profile.join("blobs/unrelated"), b"do not copy");
        write(&profile.join("local").join(ID).join("notes/todo.txt"), b"my notes");
        fs::create_dir_all(profile.join("local").join(ID).join("empty")).unwrap();
        write(&profile.join("artifacts").join(ID).join("1.log"), b"output");
        write(&profile.join("auth.json"), b"not portable");
        write(&profile.join("config.toml"), b"not portable");
        write(&prs::meta_path(&file), b"{}");
        let dest = to.dir().join("checkout");
        fs::create_dir_all(&dest).unwrap();

        let (cwd, data, fingerprint) = export(&from, ID).unwrap();
        assert_eq!(cwd, active);
        let imported = import(&to, ID, &dest, &data).unwrap();
        assert_eq!(imported, to.session_dir(&dest).join(NAME));
        assert_eq!(format::load(&imported).unwrap().cwd.as_deref(), Some(dest.as_path()));
        assert_eq!(list::header_cwd(&imported).as_deref(), Some(dest.as_path()));
        let expected = message.to_string();
        assert!(fs::read_to_string(&imported).unwrap().lines().any(|line| line == expected));
        assert!(import(&to, ID, &dest, &data).is_err());
        // History that was Archived at the source stays so.
        assert_eq!(Store::new(to.clone()).load(&imported).unwrap().0, Record::imported());
        let copied = to.profile_home();
        assert_eq!(fs::read(copied.join("local").join(ID).join("notes/todo.txt")).unwrap(), b"my notes");
        assert!(copied.join("local").join(ID).join("empty").is_dir());
        assert_eq!(fs::read(copied.join("artifacts").join(ID).join("1.log")).unwrap(), b"output");
        assert_eq!(fs::read(copied.join("blobs").join(image)).unwrap(), b"image bytes");
        assert_eq!(fs::read(copied.join("blobs").join(document)).unwrap(), b"document bytes");
        assert_eq!(fs::read(prs::meta_path(&imported)).unwrap(), b"{}");
        for path in ["config.toml", "auth.json", "blobs/unrelated"] {
            assert!(!copied.join(path).exists());
        }

        let archived = archive(&from, ID, &fingerprint).unwrap();
        assert!(!file.exists());
        assert_eq!(fs::read_to_string(&archived).unwrap(), original);
        assert_eq!(fs::read(archived.parent().unwrap().join("local/notes/todo.txt")).unwrap(), b"my notes");
        assert!(export(&from, ID).is_err());
        let (_, data, _) = export(&to, ID).unwrap();
        fs::create_dir_all(&active).unwrap();
        assert!(import(&from, ID, &active, &data).is_ok());
        assert_eq!(fs::read_to_string(archived).unwrap(), original);
    }

    #[test]
    fn only_a_stopped_unchanged_full_id_can_be_archived() {
        let tmp = mu_testutil::tmp();
        let home = Home::at(tmp.path());
        let path = source(&home);
        let local = home.profile_home().join("local").join(ID).join("file");
        write(&local, b"before export");
        assert!(export(&home, &ID[..8]).is_err());
        let (_, _, fingerprint) = export(&home, ID).unwrap();
        let open = File::open(&path).unwrap();
        try_flock(&open, libc::LOCK_EX).unwrap();
        assert!(export(&home, ID).is_err());
        assert!(archive(&home, ID, &fingerprint).is_err());
        try_flock(&open, libc::LOCK_UN).unwrap();
        write(&local, b"after export");
        let err = archive(&home, ID, &fingerprint).unwrap_err();
        assert!(err.to_string().contains("source session changed since export"));
        assert!(path.exists());
        assert_eq!(fs::read(local).unwrap(), b"after export");
    }

    #[test]
    fn an_import_whose_state_cannot_be_written_publishes_nothing() {
        let tmp = mu_testutil::tmp();
        let home = Home::at(tmp.path().join("src"));
        source(&home);
        let (_, data, _) = export(&home, ID).unwrap();
        let dest = Home::at(tmp.path().join("dst"));
        let state = dest.profile_home().join("session-state");
        write(&state, b"not a directory");
        assert!(import(&dest, ID, tmp.path(), &data).is_err());
        assert_eq!(find(&dest.profile_home(), ID).unwrap(), None);
        assert_eq!(fs::read_dir(dest.session_dir(tmp.path())).unwrap().count(), 0);

        fs::remove_file(state).unwrap();
        import(&dest, ID, tmp.path(), &data).unwrap();
        // One link and no lock left: the session can be moved on at once.
        export(&dest, ID).unwrap();
    }

    #[test]
    fn releases_session_lock_while_a_duplicate_descriptor_is_open() {
        let tmp = mu_testutil::tmp();
        let home = Home::at(tmp.path());
        source(&home);
        let (_, lock) = stopped(&home.profile_home(), ID).unwrap();
        // Like an inherited fd before exec, a dup shares the locked file description.
        let inherited = lock.0.try_clone().unwrap();
        let err = export(&home, ID).unwrap_err();
        assert_eq!(err.downcast_ref::<io::Error>().unwrap().kind(), io::ErrorKind::WouldBlock);

        drop(lock);
        export(&home, ID).unwrap();
        drop(inherited);
    }

    #[test]
    fn refuses_escaping_paths_symlinks_and_encrypted_state() {
        let tmp = mu_testutil::tmp();
        let home = Home::at(tmp.path().join("src"));
        source(&home);
        let (_, data, _) = export(&home, ID).unwrap();
        let dest = Home::at(tmp.path().join("dst"));
        let cwd = tmp.path();
        let mut bundle: Bundle = serde_json::from_slice(&data).unwrap();
        bundle.entries.insert("local".into(), None);
        bundle.entries.insert("local/../auth.json".into(), Some(STANDARD.encode(b"not portable")));
        assert!(import(&dest, ID, cwd, &encode(&bundle).unwrap()).is_err());
        assert!(!dest.profile_home().exists());

        let link = home.profile_home().join("local").join(ID).join("outside");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        let auth = home.profile_home().join("auth.json");
        write(&auth, b"not portable");
        symlink(auth, &link).unwrap();
        assert!(export(&home, ID).is_err());
        fs::remove_file(link).unwrap();

        write(&home.profile_home().join("keys/state.key"), b"key marker");
        assert!(export(&home, ID).is_err());
        write(&dest.profile_home().join("keys/state.key"), b"key marker");
        assert!(import(&dest, ID, cwd, &data).is_err());
    }
}
