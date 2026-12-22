//! The sample host's own files and memory history. No filesystem, plugin or git process is involved.

use std::collections::BTreeMap;

use mu_front::host::memory::{MemoryConfigChange, PLUGIN_REQUEST, PluginRequest, SET_MEMORY_CONFIG};
use mu_front::host::plans::{READ_FILE, ReadFile, WRITE_FILE, WriteFile};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::host_settings::Answered;
use crate::settings_memory::{MemoryCommit, MemoryFile, MemoryFiles, MemoryHistory, MemoryNote};

const HOME: &str = "/home/demo";
const ROOT: &str = "/home/demo/.mu/memory";
const USER: &str = "/home/demo/.mu/memory/user.md";
const BEFORE: &str = "Prefer short summaries.\n";
const AFTER: &str = "Prefer short summaries.\n§\nKeep release notes brief.\n";
const NOTE: &str =
    "---\ndescription: Check the release checklist\ntype: reference\n---\n\nReview the checklist before a release.\n";
const TIME: &str = "2026-12-01T10:00:00Z";

struct Change {
    commit: MemoryCommit,
    before: String,
    after: String,
    patch: String,
}

pub(super) struct Sample {
    text: BTreeMap<String, String>,
    review: bool,
    user_cap: u64,
    project_cap: u64,
    changes: Vec<Change>,
}

impl Default for Sample {
    fn default() -> Self {
        let mut sample = Self {
            text: BTreeMap::from([(USER.into(), AFTER.into())]),
            review: true,
            user_cap: 1500,
            project_cap: 4000,
            changes: Vec::new(),
        };
        let project = project_path(HOME);
        sample.text.insert(project.clone(), "Check the release checklist before tagging.\n".into());
        sample.text.insert(note_path(&project), NOTE.into());
        sample.commit(
            "Record release note preference".into(),
            BEFORE.into(),
            AFTER.into(),
            "@@ -1 +1,3 @@\n Prefer short summaries.\n+§\n+Keep release notes brief.\n".into(),
        );
        sample
    }
}

fn project_path(dir: &str) -> String {
    format!("{ROOT}/projects/{}/memory.md", dir.replace('/', "-"))
}

fn note_path(project: &str) -> String {
    format!("{}/notes/release-checklist.md", project.trim_end_matches("/memory.md"))
}

fn decode<T: DeserializeOwned>(args: &Value) -> Result<T, String> {
    serde_json::from_value(args.clone()).map_err(|e| format!("bad arguments: {e}"))
}

impl Sample {
    pub(super) fn call(&mut self, call: &str, args: &Value) -> Option<Answered> {
        let answer = match call {
            PLUGIN_REQUEST => decode(args).and_then(|r| self.request(r)),
            READ_FILE => decode::<ReadFile>(args).and_then(|a| {
                self.text
                    .get(a.path.to_string_lossy().as_ref())
                    .map(|s| json!(s))
                    .ok_or_else(|| "the host did not list this file".into())
            }),
            WRITE_FILE => decode::<WriteFile>(args).and_then(|a| {
                let file =
                    self.text.get_mut(a.path.to_string_lossy().as_ref()).ok_or("the host did not list this file")?;
                *file = a.text;
                Ok(Value::Null)
            }),
            SET_MEMORY_CONFIG => decode(args).and_then(|change| self.configure(change)),
            _ => return None,
        };
        Some(answer.map_or_else(Answered::err, Answered::ok))
    }

    fn configure(&mut self, change: MemoryConfigChange) -> Result<Value, String> {
        change.validate()?;
        match change {
            MemoryConfigChange::Review(on) => self.review = on,
            MemoryConfigChange::UserCap(n) => self.user_cap = n as u64,
            MemoryConfigChange::ProjectCap(n) => self.project_cap = n as u64,
        }
        Ok(Value::Null)
    }

    fn request(&mut self, req: PluginRequest) -> Result<Value, String> {
        let p = req.params;
        if req.plugin != "memory" {
            return Err("the host answers requests for the memory plugin only".into());
        }
        match req.method.as_str() {
            "memory/files" => self.files(p["cwd"].as_str().unwrap_or(HOME)).map(|f| json!(f)),
            "memory/log" => {
                let limit = p["limit"].as_u64().unwrap_or(50).clamp(1, 200) as usize;
                let commits = self.changes.iter().rev().take(limit).map(|c| c.commit.clone()).collect();
                Ok(json!(MemoryHistory { history: true, commits }))
            }
            "memory/show" | "memory/revert" => {
                let sha = p["sha"].as_str().unwrap_or_default();
                let change = self.changes.iter().find(|c| c.commit.sha == sha).ok_or("no such memory commit")?;
                if req.method == "memory/show" {
                    let text = format!(
                        "{}\n{TIME}\n\ndiff --git a/user.md b/user.md\n--- a/user.md\n+++ b/user.md\n{}",
                        change.commit.message, change.patch
                    );
                    return Ok(json!({ "text": text }));
                }
                if self.text[USER] != change.after {
                    return Err("cannot revert: a later change touches the same lines; edit the file by hand".into());
                }
                let (before, after) = (change.after.clone(), change.before.clone());
                let patch = format!(
                    "-{}\n+{}\n",
                    before.trim_end().replace('\n', "\n-"),
                    after.trim_end().replace('\n', "\n+")
                );
                let subject = format!("Revert \"{}\"", change.commit.message);
                self.text.insert(USER.into(), after.clone());
                self.commit(subject, before, after, patch);
                Ok(json!({ "ok": true }))
            }
            _ => Err(format!("unknown method {}", req.method)),
        }
    }

    fn commit(&mut self, message: String, before: String, after: String, patch: String) {
        let sha = format!("{:07x}{:033x}", self.changes.len() + 1, 0);
        let commit = MemoryCommit { sha, time: TIME.into(), message, files: vec!["user.md".into()] };
        self.changes.push(Change { commit, before, after, patch });
    }

    fn files(&mut self, dir: &str) -> Result<MemoryFiles, String> {
        if !dir.starts_with('/') {
            return Err(format!("{dir}: use an existing absolute directory on the host"));
        }
        let project = project_path(dir);
        self.text.entry(project.clone()).or_default();
        let file = |label: &str, path: &str, cap| MemoryFile {
            label: label.into(),
            path: path.into(),
            size: self.text[path].chars().count() as u64,
            cap,
        };
        let path = note_path(&project);
        let notes = if self.text.contains_key(&path) {
            vec![MemoryNote {
                slug: "release-checklist".into(),
                path,
                description: "Check the release checklist".into(),
                kind: "reference".into(),
            }]
        } else {
            Vec::new()
        };
        Ok(MemoryFiles {
            checkout: dir.into(),
            history: true,
            review: self.review,
            queue: 2,
            files: vec![file("User", USER, self.user_cap), file("This repository", &project, self.project_cap)],
            notes,
        })
    }
}
