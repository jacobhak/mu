//! The host's memory files, review settings and history. File access is authorized by listing memory first.

use mu_front::host::memory::{MemoryConfigChange, PLUGIN_REQUEST, PluginRequest, SET_MEMORY_CONFIG};
use mu_front::host::plans::{READ_FILE, ReadFile, WRITE_FILE, WriteFile};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::settings::HostChannel;
use crate::{MobileError, failed};

pub(crate) const CALLS: &[&str] = &[PLUGIN_REQUEST, READ_FILE, WRITE_FILE, SET_MEMORY_CONFIG];

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, uniffi::Record)]
pub struct MemoryFiles {
    pub checkout: String,
    pub history: bool,
    pub review: bool,
    pub queue: u64,
    pub files: Vec<MemoryFile>,
    pub notes: Vec<MemoryNote>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, uniffi::Record)]
pub struct MemoryFile {
    pub label: String,
    pub path: String,
    pub size: u64,
    pub cap: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, uniffi::Record)]
pub struct MemoryNote {
    pub slug: String,
    pub path: String,
    pub description: String,
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, uniffi::Record)]
pub struct MemoryHistory {
    pub history: bool,
    pub commits: Vec<MemoryCommit>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, uniffi::Record)]
pub struct MemoryCommit {
    pub sha: String,
    pub time: String,
    pub message: String,
    pub files: Vec<String>,
}

#[derive(Deserialize)]
struct CommitDiff {
    text: String,
}

#[derive(Deserialize)]
struct Reverted {
    ok: bool,
}

impl HostChannel {
    fn memory_request<R: serde::de::DeserializeOwned>(&self, method: &str, params: Value) -> Result<R, MobileError> {
        self.require_wire(44, "Memory Settings")?;
        self.typed(
            PLUGIN_REQUEST,
            &PluginRequest { plugin: "memory".into(), method: method.into(), params, timeout_secs: 10 },
        )
    }

    fn memory_check_path(&self, dir: String, path: &str) -> Result<(), MobileError> {
        // A Settings stream may have reconnected since the file was selected. List it on this stream before
        // asking the host to open it; if it no longer exists in the list, don't allow the edit to recreate it.
        let files = self.memory_files(dir)?;
        if files.files.iter().any(|f| f.path == path) || files.notes.iter().any(|n| n.path == path) {
            Ok(())
        } else {
            Err(failed("This file is no longer listed in memory. Go back and open the file again."))
        }
    }
}

#[uniffi::export]
impl HostChannel {
    /// Lists the memory at a host directory, or at the host's starting directory if empty.
    pub fn memory_files(&self, dir: String) -> Result<MemoryFiles, MobileError> {
        let dir = dir.trim();
        let params = if dir.is_empty() { Value::Null } else { json!({ "cwd": dir }) };
        self.memory_request("memory/files", params)
    }

    pub fn memory_read_file(&self, dir: String, path: String) -> Result<String, MobileError> {
        self.memory_check_path(dir, &path)?;
        self.typed(READ_FILE, &ReadFile { path: path.into(), missing_ok: true })
    }

    /// Like the desktop editor, saves a hand edit. The plugin commits hand edits before its next automated write.
    pub fn memory_write_file(&self, dir: String, path: String, text: String) -> Result<(), MobileError> {
        self.memory_check_path(dir, &path)?;
        self.typed(WRITE_FILE, &WriteFile { path: path.into(), text })
    }

    pub fn memory_history(&self) -> Result<MemoryHistory, MobileError> {
        self.memory_request("memory/log", json!({ "limit": 50 }))
    }

    pub fn memory_diff(&self, sha: String) -> Result<String, MobileError> {
        self.memory_request::<CommitDiff>("memory/show", json!({ "sha": sha })).map(|r| r.text)
    }

    pub fn memory_revert(&self, sha: String) -> Result<(), MobileError> {
        let answer: Reverted = self.memory_request("memory/revert", json!({ "sha": sha }))?;
        if answer.ok { Ok(()) } else { Err(failed("The host did not revert the memory change")) }
    }

    pub fn memory_set_review(&self, on: bool) -> Result<(), MobileError> {
        self.require_wire(44, "Memory Settings")?;
        self.typed(SET_MEMORY_CONFIG, &MemoryConfigChange::Review(on))
    }

    pub fn memory_set_cap(&self, project: bool, cap: i64) -> Result<(), MobileError> {
        self.require_wire(44, "Memory Settings")?;
        let change = if project { MemoryConfigChange::ProjectCap(cap) } else { MemoryConfigChange::UserCap(cap) };
        self.typed(SET_MEMORY_CONFIG, &change)
    }
}

#[cfg(test)]
mod tests {
    use crate::MobileClient;

    const DIR: &str = "/home/demo/code/notes-ios";

    #[test]
    fn memory_files_and_configuration_read_back_in_the_same_workspace() {
        let workspace = MobileClient::sample_workspace().unwrap();
        let first = workspace.open_host_channel("sample".into()).unwrap();
        let files = first.memory_files(String::new()).unwrap();
        let user = files.files.iter().find(|f| f.label == "User").unwrap();
        let note = &files.notes[0];
        assert_eq!(note.kind, "reference");
        assert!(first.memory_read_file(String::new(), note.path.clone()).unwrap().contains(&note.description));
        let project = first.memory_files(DIR.into()).unwrap();
        assert_eq!(project.checkout, DIR);
        assert_eq!(project.files[0].path, user.path);
        assert_ne!(project.files[1].path, files.files[1].path);
        assert!(first.memory_files("relative".into()).is_err());
        assert!(first.memory_write_file(DIR.into(), note.path.clone(), "wrong project".into()).is_err());
        first.memory_write_file(DIR.into(), user.path.clone(), "Keep release notes brief.\n".into()).unwrap();
        first.memory_set_review(false).unwrap();
        first.memory_set_cap(false, 950).unwrap();
        assert!(first.memory_set_cap(true, 0).is_err());
        first.close();

        let again = workspace.open_host_channel("sample".into()).unwrap();
        let saved = again.memory_files(DIR.into()).unwrap();
        assert!(!saved.review);
        assert_eq!((saved.files[0].size, saved.files[0].cap, saved.files[1].cap), (26, 950, 4000));
        assert_eq!(again.memory_read_file(DIR.into(), user.path.clone()).unwrap(), "Keep release notes brief.\n");
    }

    #[test]
    fn memory_history_revert_adds_a_commit_and_restores_the_file() {
        let workspace = MobileClient::sample_workspace().unwrap();
        let c = workspace.open_host_channel("sample".into()).unwrap();
        let files = c.memory_files(String::new()).unwrap();
        let user = files.files[0].path.clone();
        let history = c.memory_history().unwrap();
        let commit = &history.commits[0];
        let before = c.memory_read_file(String::new(), user.clone()).unwrap();
        let patch = c.memory_diff(commit.sha.clone()).unwrap();
        assert!(before.contains("Keep release notes brief."));
        assert!(patch.contains("+Keep release notes brief."));
        assert!(c.memory_revert("not-a-commit".into()).is_err());
        assert_eq!(c.memory_history().unwrap(), history);
        c.memory_revert(commit.sha.clone()).unwrap();

        let restored = c.memory_read_file(String::new(), user).unwrap();
        assert_eq!(restored, "Prefer short summaries.\n");
        let log = c.memory_history().unwrap();
        assert_eq!(log.commits.len(), history.commits.len() + 1);
        assert!(log.commits[0].message.starts_with("Revert"));
        assert_eq!(log.commits[1], *commit);
    }
}
