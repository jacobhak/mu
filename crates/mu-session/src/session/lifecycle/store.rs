//! `<profile>/session-state`: one private record per session that has one, and the boundary file, which
//! says what a session without a record is. No title, directory or conversation text is kept.

use super::super::file::SessionFile;
use super::super::list::{id_of, valid_id};
use super::super::owner;
use mu_base::lifecycle::{OperationId, Record, SessionId};
use mu_base::process::try_flock;
use mu_common::fs::{create_private_dir, write_private};
use mu_common::paths::Home;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io;
use std::marker::PhantomData;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Weak;

const VERSION: u32 = 1;
/// Records are named by session id, which cannot contain `_`.
const BOUNDARY: &str = "_boundary.json";

/// Sessions whose file name is older than `before` are imported history, except the `active` ones.
#[derive(Serialize, Deserialize)]
pub(super) struct Boundary {
    version: u32,
    before: String,
    active: BTreeSet<String>,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    version: u32,
    #[serde(flatten)]
    record: Record,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_operation: Option<OperationId>,
    /// A print run's session: history, not an inbox item. Any later write lifts it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    transient: bool,
}

/// The format of the time a session file's name starts with.
pub(crate) fn file_stamp(at: jiff::Timestamp) -> String {
    at.strftime("%Y-%m-%dT%H-%M-%S-%3fZ").to_string()
}

/// The right to change one session's record: the holder's own session lock, or a lock taken on a
/// dormant transcript. Held while the record is read and replaced.
pub struct Writer<'a> {
    id: SessionId,
    dormant: Option<File>,
    /// Dead once the holder's `SessionFile` let its lock go.
    lease: Weak<()>,
    owner: PhantomData<&'a SessionFile>,
}

impl Writer<'_> {
    pub(crate) fn owned(path: &Path, lease: Weak<()>) -> Self {
        Self { id: SessionId(id_of(path)), dormant: None, lease, owner: PhantomData }
    }

    pub(super) fn lease(&self) -> Weak<()> {
        self.lease.clone()
    }

    /// Locks a transcript nobody holds. `WouldBlock` when somebody does.
    pub fn dormant(path: &Path) -> io::Result<Writer<'static>> {
        let file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path)?;
        try_flock(&file, libc::LOCK_EX)?;
        let (held, at_path) = (file.metadata()?, std::fs::metadata(path)?);
        if (held.dev(), held.ino()) != (at_path.dev(), at_path.ino()) {
            return Err(io::Error::new(io::ErrorKind::NotFound, "the session moved"));
        }
        Ok(Writer { id: SessionId(id_of(path)), dormant: Some(file), lease: Weak::new(), owner: PhantomData })
    }

    pub fn id(&self) -> &SessionId {
        &self.id
    }
}

impl Drop for Writer<'_> {
    fn drop(&mut self) {
        // A forked child can keep this file description alive until exec.
        if let Some(file) = &self.dormant {
            let _ = try_flock(file, libc::LOCK_UN);
        }
    }
}

/// The lifecycle records of one profile.
#[derive(Clone)]
pub struct Store {
    home: Home,
}

/// Why no session file answers to an id.
#[derive(Debug, PartialEq, Eq)]
pub enum Missing {
    NotFound,
    Ambiguous,
}

impl Store {
    pub fn new(home: Home) -> Self {
        Self { home }
    }

    pub(super) fn home(&self) -> &Home {
        &self.home
    }

    pub(super) fn root(&self) -> PathBuf {
        self.home.profile_home().join("session-state")
    }

    /// Every session file of the profile.
    pub(super) fn session_files(&self) -> io::Result<Vec<PathBuf>> {
        let mut out = Vec::new();
        let buckets = match std::fs::read_dir(self.home.profile_home().join("sessions")) {
            Ok(dirs) => dirs,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(e),
        };
        for bucket in buckets {
            let bucket = bucket?;
            if !bucket.file_type()?.is_dir() {
                continue;
            }
            for entry in std::fs::read_dir(bucket.path())? {
                let entry = entry?;
                let path = entry.path();
                if path.extension().is_some_and(|x| x == "jsonl") && entry.file_type()?.is_file() {
                    out.push(path);
                }
            }
        }
        Ok(out)
    }

    /// The one session file with the full id `id`.
    pub fn resolve(&self, id: &SessionId) -> Result<PathBuf, Missing> {
        if !valid_id(&id.0) {
            return Err(Missing::NotFound);
        }
        let mut found = self.session_files().unwrap_or_default().into_iter().filter(|p| id_of(p) == id.0);
        match (found.next(), found.next()) {
            (Some(path), None) => Ok(path),
            (None, _) => Err(Missing::NotFound),
            (Some(_), Some(_)) => Err(Missing::Ambiguous),
        }
    }

    pub(super) fn boundary(&self) -> io::Result<Option<Boundary>> {
        read_json(&self.root().join(BOUNDARY), |b: &Boundary| b.version)
    }

    /// Draws the upgrade boundary on first use: sessions somebody holds now stay Active, the rest of the
    /// existing history reads as imported Archived. An error leaves it undrawn, to try again.
    pub fn initialize(&self) -> io::Result<()> {
        let path = self.root().join(BOUNDARY);
        if path.exists() {
            return Ok(());
        }
        create_private_dir(&self.root())?;
        let guard = File::open(self.root())?;
        try_flock_waiting(&guard)?;
        if path.exists() {
            return Ok(());
        }
        let before = file_stamp(jiff::Timestamp::now());
        let active = self
            .session_files()?
            .into_iter()
            .filter(|p| !owner::is_free(p))
            .map(|p| id_of(&p))
            .collect::<BTreeSet<_>>();
        write_json(&path, &Boundary { version: VERSION, before, active })
    }

    fn record_path(&self, id: &SessionId) -> io::Result<PathBuf> {
        if !valid_id(&id.0) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid session id"));
        }
        Ok(self.root().join(format!("{}.json", id.0)))
    }

    fn stored(&self, id: &SessionId) -> io::Result<Option<Stored>> {
        read_json(&self.record_path(id)?, |s: &Stored| s.version)
    }

    /// The effective record of the session file `path`, and the last operation applied to it. A corrupt or
    /// newer record is an error, never a missing one.
    pub fn load(&self, path: &Path) -> io::Result<(Record, Option<OperationId>)> {
        match self.recorded(path)? {
            Some(recorded) => Ok(recorded),
            None => Ok((unrecorded(path, self.boundary()?.as_ref()), None)),
        }
    }

    /// The record file alone.
    pub(super) fn recorded(&self, path: &Path) -> io::Result<Option<(Record, Option<OperationId>)>> {
        Ok(self.stored(&SessionId(id_of(path)))?.map(|s| (s.record, s.last_operation)))
    }

    /// Replaces the record durably.
    pub fn write(&self, writer: &Writer<'_>, record: &Record, operation: Option<&OperationId>) -> io::Result<()> {
        // Before any record exists, so that drawing the boundary cannot race a write.
        self.initialize()?;
        let stored =
            Stored { version: VERSION, record: record.clone(), last_operation: operation.cloned(), transient: false };
        write_json(&self.record_path(writer.id())?, &stored)
    }

    /// Records that a new session belongs to a print run, so that lists leave it out.
    pub fn mark_transient(&self, writer: &Writer<'_>) -> io::Result<()> {
        self.initialize()?;
        let stored = Stored { version: VERSION, record: Record::active(), last_operation: None, transient: true };
        write_json(&self.record_path(writer.id())?, &stored)
    }

    /// Whether `path` is marked transient (a print-run session not yet used interactively).
    pub fn is_transient(&self, path: &Path) -> bool {
        self.stored(&SessionId(id_of(path))).is_ok_and(|s| s.is_some_and(|s| s.transient))
    }
}

/// Whether `reply` is still the last assistant message of the session's active branch and no user
/// input follows it, so the conversation has not moved past an offer made under it.
pub(super) fn offer_current(path: &Path, reply: &mu_base::lifecycle::ReplyId) -> bool {
    use mu_base::message::Message;
    crate::session::format::load(path).is_ok_and(|loaded| {
        loaded
            .messages
            .iter()
            .zip(&loaded.entry_ids)
            .rev()
            .find(|(m, _)| matches!(m, Message::Assistant { .. } | Message::User { synthetic: false, .. }))
            .is_some_and(|(m, id)| matches!(m, Message::Assistant { .. }) && *id == reply.0)
    })
}

/// What a session without a record file is.
pub(super) fn unrecorded(path: &Path, boundary: Option<&Boundary>) -> Record {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let imported = boundary.is_some_and(|b| {
        name.split_once('_').is_some_and(|(stamp, _)| stamp < b.before.as_str()) && !b.active.contains(&id_of(path))
    });
    if imported { Record::imported() } else { Record::active() }
}

fn try_flock_waiting(file: &File) -> io::Result<()> {
    let deadline = std::time::Instant::now() + super::super::owner::LOCK_RETRY;
    loop {
        match try_flock(file, libc::LOCK_EX) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            other => return other,
        }
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path, version: fn(&T) -> u32) -> io::Result<Option<T>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let unreadable =
        |why: &str| io::Error::new(io::ErrorKind::InvalidData, format!("session state {}: {why}", path.display()));
    let value: T = serde_json::from_slice(&bytes).map_err(|e| unreadable(&e.to_string()))?;
    if version(&value) != VERSION {
        return Err(unreadable("written by another version of mu"));
    }
    Ok(Some(value))
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    write_private(path, &serde_json::to_vec(value)?)
}

#[cfg(test)]
#[path = "ownership_tests.rs"]
mod ownership_tests;
