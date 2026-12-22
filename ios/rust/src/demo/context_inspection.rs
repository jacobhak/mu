use mu_front::host::completion::{PLUGINS, PluginRow, SKILLS, SkillRow};
use mu_front::host::context::{CONTEXT_CHANGE, CONTEXT_STATUS, Change, RefusedImport, TrustStatus};
use serde_json::{Value, json};
use std::path::PathBuf;

const TOOLBOX: &str = "/home/demo/code/toolbox";
const PENDING: &str = "/home/demo/shared/release-guide";

pub(super) struct Sample {
    trusted: Vec<PathBuf>,
}

impl Default for Sample {
    fn default() -> Self {
        Self { trusted: vec!["/home/demo/shared/style".into()] }
    }
}

impl Sample {
    pub(super) fn call(&mut self, name: &str, args: &Value, cwd: &str) -> Option<Result<Value, String>> {
        Some(match name {
            SKILLS => Ok(json!(Self::skills(cwd))),
            PLUGINS => Ok(json!([
                PluginRow {
                    name: "mcp:docs".into(),
                    label: "HTTP · agent".into(),
                    running: true,
                    extra: "3 tools".into()
                },
                PluginRow { name: "predict".into(), label: "on demand".into(), running: false, extra: String::new() },
            ])),
            CONTEXT_STATUS => Ok(json!(self.status(cwd))),
            CONTEXT_CHANGE => self.change(args, cwd).map(|()| Value::Null),
            _ => return None,
        })
    }

    fn skills(cwd: &str) -> Vec<SkillRow> {
        let mut skills = vec![SkillRow {
            name: "local-checklist".into(),
            hidden: true,
            description: "The profile's private checklist.".into(),
        }];
        if cwd == TOOLBOX {
            skills.insert(
                0,
                SkillRow {
                    name: "release-notes".into(),
                    hidden: false,
                    description: "Check the release notes before publishing.".into(),
                },
            );
        }
        skills
    }

    fn status(&self, cwd: &str) -> TrustStatus {
        let path = PathBuf::from(PENDING);
        let refused = if cwd == TOOLBOX && !self.trusted.contains(&path) {
            vec![RefusedImport {
                importer: format!("{TOOLBOX}/AGENTS.md").into(),
                path: path.join("checklist.md"),
                dir: path,
            }]
        } else {
            Vec::new()
        };
        TrustStatus { trusted: self.trusted.clone(), refused }
    }

    fn change(&mut self, args: &Value, cwd: &str) -> Result<(), String> {
        let change: Change = serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
        let dir = change.reviewed_dir(&self.status(cwd))?;
        match change {
            Change::Grant(_) => self.trusted.push(dir.to_path_buf()),
            Change::Revoke(_) => self.trusted.retain(|listed| listed.as_path() != dir),
        }
        Ok(())
    }
}
