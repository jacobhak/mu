//! The subjects of one call: what it reads, writes or runs, each with what the mode must grant for it.

use super::Access;
use super::bash::{BashAnalysis, analyze};
use super::verdict::{Gate, Subject};
use crate::tools::Tools;
use crate::tools::edit::Target;
use crate::tools::uri::physical;
use mu_base::permissions::Capability;
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(super) struct Call {
    pub subjects: Vec<Subject>,
    pub bash: Option<BashAnalysis>,
    /// The directory a bash call starts in.
    pub bash_dir: PathBuf,
}

pub(super) enum CallError {
    /// The tool will report arguments that do not fit it.
    Args,
    Refused(&'static str),
}

/// The subjects of one call. A tool declares whether it only reads, may change things, or is judged
/// from its arguments.
pub(super) fn classify(tools: &Tools, gate: &Gate, name: &str, args: &Value) -> Result<Call, CallError> {
    let access = tools.access(name);
    if access == Access::ByArgs
        && let Some(call) = by_args(tools, gate, name, args)?
    {
        return Ok(call);
    }
    let text = if name == "fetch" { args["url"].as_str().unwrap_or("") } else { "" };
    let needs = match access {
        Access::Read if name == "fetch" && !gate.searched_url(text) => Capability::Network,
        Access::Read => Capability::ReadProject,
        _ => Capability::Exec,
    };
    let subject = Subject::new(name, text, needs);
    Ok(Call { subjects: vec![subject], bash: None, bash_dir: tools.cwd.clone() })
}

/// Whether a `bash` call runs only read-only commands: no `cd`, assignment, redirect, `pty` or `async`.
pub fn read_only_bash(args: &Value) -> bool {
    if args["pty"].as_bool() == Some(true) || args["async"].as_bool() == Some(true) {
        return false;
    }
    let Some(cmd) = args["command"].as_str() else { return false };
    let a = analyze(cmd);
    a.parsed
        && !a.cmds.is_empty()
        && a.unplaced_from.is_none()
        && a.cmds.iter().all(|c| c.readonly && !c.assigns && c.writes.is_empty())
}

/// Scheduling only: the permission verdict still decides whether the call may run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolEffect {
    Read,
    Exec,
    Write,
}

impl Tools {
    pub fn tool_effect(&self, name: &str, args: &Value) -> ToolEffect {
        use ToolEffect::*;
        use mu_provider::auth::{
            store::Store,
            web::{WebStatus, status},
        };
        if self.is_mode_tool(name) {
            return Write;
        }
        match name {
            "read" | "grep" | "glob" | "present" => Read,
            "bash" if read_only_bash(args) => Read,
            // Only foreground jobs run in independent shells.
            "bash" if self.jobs.is_some() && args["pty"] != true && args["async"] != true => Exec,
            "web_search" if self.plugins.is_interactive() && matches!(status(&Store::new()), WebStatus::NotSetUp) => {
                Write
            }
            _ if !crate::tools::is_builtin(name) && self.access(name) == Access::Read => Read,
            _ => Write,
        }
    }
}

/// The file and shell tools, judged from their arguments; `None` for a name that is not one of them.
fn by_args(tools: &Tools, gate: &Gate, name: &str, args: &Value) -> Result<Option<Call>, CallError> {
    let mut call = Call { subjects: Vec::new(), bash: None, bash_dir: tools.cwd.clone() };
    if name == "bash" {
        let Some(cmd) = args["command"].as_str() else { return Err(CallError::Args) };
        let pty = args["pty"].as_bool() == Some(true);
        let dir = tools.bash_dir(args["cwd"].as_str(), pty, args["async"].as_bool() == Some(true));
        let analysis = analyze(cmd);
        for (i, c) in analysis.cmds.iter().enumerate() {
            let needs = if gate.readonly_bash && analysis.parsed && c.readonly {
                let outside = c.paths.iter().any(|w| word_outside(gate, &dir, &analysis, i, w.prefix.as_deref()));
                if outside { Capability::ReadOutside } else { Capability::ReadProject }
            } else {
                Capability::Exec
            };
            call.subjects.push(Subject {
                no_allow: c.assigns || !analysis.parsed,
                also: c.forms.clone(),
                ..Subject::new(name, c.text.clone(), needs)
            });
        }
        if analysis.cmds.is_empty() {
            // A line that holds no command we can see is one the shell may read differently.
            call.subjects.push(Subject::new(name, cmd, Capability::Exec));
        }
        // An output redirect is a write of its own, whatever command carries it.
        let mut seen: Vec<(&str, Option<PathBuf>)> = Vec::new();
        for (i, c) in analysis.cmds.iter().enumerate() {
            for w in &c.writes {
                let at = w.path.as_deref().filter(|p| placed(&analysis, i, p)).map(|p| place(&dir, p));
                if seen.iter().any(|(t, a)| *t == w.text && *a == at) {
                    continue;
                }
                call.subjects.push(match &at {
                    Some(p) => gate.write_subject("write", p),
                    None => Subject { no_allow: true, ..Subject::new("write", w.text.clone(), Capability::Exec) },
                });
                seen.push((&w.text, at));
            }
        }
        if pty {
            // The login shell's grammar is not the classifier's: nothing it says is trusted.
            for s in &mut call.subjects {
                s.needs = Capability::Exec;
                s.no_allow = true;
            }
        }
        call.bash = Some(analysis);
        call.bash_dir = dir;
        return Ok(Some(call));
    }
    if name == "write" {
        let a: crate::tools::write::Args = serde_json::from_value(args.clone()).map_err(|_| CallError::Args)?;
        for raw in a.paths() {
            call.subjects.push(match tools.resolve(&raw) {
                Ok(r) if r.scheme.is_some() => Subject::new(name, raw, Capability::ReadProject),
                Ok(r) => gate.write_subject(name, &physical(&r.path)),
                Err(_) => Subject::new(name, raw, Capability::Exec),
            });
        }
        return Ok(Some(call));
    }
    if name == "edit" {
        let a: crate::tools::edit::Args = serde_json::from_value(args.clone()).map_err(|_| CallError::Args)?;
        let targets = a.targets(tools).unwrap_or_default();
        call.subjects.extend(targets.into_iter().map(|target| edit_subject(gate, target)));
        if call.subjects.is_empty() {
            // A payload that names no target we can read is one the editor may read differently.
            call.subjects.push(Subject { no_allow: true, ..Subject::new(name, "", Capability::Exec) });
        }
        return Ok(Some(call));
    }
    let read = if name == "read" {
        Some(serde_json::from_value::<crate::tools::read::Args>(args.clone()).map_err(|_| CallError::Args)?)
    } else {
        None
    };
    if let Some(url) = read.as_ref().and_then(crate::tools::read::Args::git_url) {
        use crate::tools::git::Reach;
        let mut subject = match tools.git_reach(url) {
            Some(Reach::Report(root)) => {
                gate.check_git_report(&root).map_err(CallError::Refused)?;
                gate.read_subject(name, &root)
            }
            Some(Reach::Entry(p)) => gate.read_subject(name, &p),
            // The tool refuses it, so there is nothing to disclose.
            None => Subject::new(name, url, Capability::ReadProject),
        };
        subject.also.push(url.to_string());
        if let Some(authored) = args["path"].as_str().filter(|&p| p != url) {
            subject.also.push(authored.to_string());
        }
        call.subjects.push(subject);
        return Ok(Some(call));
    }
    if matches!(name, "read" | "grep" | "glob") {
        let raw = match read {
            Some(a) => tools.read_file(a.path()).path,
            None => args["path"].as_str().unwrap_or(".").to_string(),
        };
        call.subjects.push(match tools.resolve(&raw) {
            Ok(r) if r.scheme.is_some() => Subject::new(name, raw, Capability::ReadProject),
            Ok(r) => gate.read_subject(name, &physical(&r.path)),
            Err(_) => Subject::new(name, raw, Capability::ReadOutside),
        });
        return Ok(Some(call));
    }
    if name == "present" {
        // Each item is a read of its file; the pictures a report embeds are judged when the tool runs.
        let a: crate::tools::present::Args = serde_json::from_value(args.clone()).map_err(|_| CallError::Args)?;
        for raw in a.paths() {
            call.subjects.push(match tools.resolve_read(&raw) {
                Ok(r) if r.scheme.is_some() => Subject::new("read", raw, Capability::ReadProject),
                Ok(r) => gate.read_subject("read", &physical(&r.path)),
                Err(_) => Subject::new("read", raw, Capability::ReadOutside),
            });
        }
        return Ok(Some(call));
    }
    if name == "set_cwd" {
        let raw = args["path"].as_str().ok_or(CallError::Args)?;
        // The tool's own rule applies in every mode; a target outside the project root is also a write there.
        call.subjects.push(Subject::new(name, raw, Capability::ReadProject));
        if let Ok(target) = tools.set_cwd_target(raw)
            && !gate.inside(&target)
        {
            // The directory is what is written into, so a deny or ask rule for `<dir>/*` covers it.
            let mut s = gate.write_subject("write", &target);
            s.also.push(format!("{}/", target.display()));
            call.subjects.push(s);
        }
        return Ok(Some(call));
    }
    Ok(None)
}

fn edit_subject(gate: &Gate, target: Target) -> Subject {
    match target.abs {
        Some(abs) if target.exact => gate.write_subject("edit", &abs),
        Some(abs) if !target.internal => gate.write_subject("edit", &physical(&abs)),
        // Internal pages stay inside mu's own; omp-edit refuses a target it cannot resolve.
        _ => Subject::new("edit", target.authored, Capability::ReadProject),
    }
}

/// The file a word of a bash command names, from the directory the command runs in.
pub(super) fn place(dir: &Path, word: &str) -> PathBuf {
    physical(&if Path::new(word).is_absolute() { PathBuf::from(word) } else { dir.join(word) })
}

/// Whether command `i` runs where `place` expects it: an absolute word does not care.
fn placed(a: &BashAnalysis, i: usize, word: &str) -> bool {
    Path::new(word).is_absolute() || a.unplaced_from.is_none_or(|n| i < n)
}

/// Whether a path word of command `i` may point outside the project: an expansion decides it, an
/// earlier `cd` moved the command, or it lies there.
pub(super) fn word_outside(gate: &Gate, dir: &Path, a: &BashAnalysis, i: usize, prefix: Option<&str>) -> bool {
    match prefix {
        Some(p) => !placed(a, i, p) || !gate.inside(&place(dir, p)),
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sloppy_deletion_permission_uses_every_targets_physical_path() {
        use super::super::{Permissions, verdict::Outcome};
        use mu_base::config::MuPermissions;
        use mu_base::permissions::{Action, PermissionMode, Rule, RuleSet};

        let root = mu_testutil::tmp();
        let outside = mu_testutil::tmp();
        let protected = outside.path().join("keep this.txt");
        std::fs::write(&protected, "protected\n").unwrap();
        let mut tools = Tools::for_test();
        tools.cwd = root.path().to_path_buf();
        let p = Permissions::new(&MuPermissions {
            mode: PermissionMode::Edits,
            readonly_bash: true,
            rules: RuleSet(vec![(
                "edit".into(),
                Rule { pattern: protected.display().to_string(), action: Action::Deny },
            )]),
        });
        let gate = p.gate(&tools.cwd);
        let input = format!("@@:delete inside.txt\n@@:delete {}", json!(protected));
        let targets = tools.edit_targets_in(omp_edit::EditMode::Sloppy, &input).unwrap();
        let subjects = targets.into_iter().map(|target| edit_subject(&gate, target)).collect::<Vec<_>>();
        assert_eq!(subjects.len(), 2);
        assert_eq!(subjects[0].needs, Capability::WriteProject);
        assert_eq!(subjects[1].needs, Capability::Exec);
        assert_eq!(subjects[1].abs.as_deref(), protected.to_str());
        assert!(matches!(gate.decide(&subjects[..1]).0, Outcome::Allow));
        assert!(matches!(gate.decide(&subjects).0, Outcome::Deny(hit) if hit.subject == 1));
    }

    #[test]
    fn the_commands_a_shell_arm_scout_is_told_to_use_are_read_only() {
        for command in [
            "rg -n foo src",
            "fd -e rs",
            "rg --files",
            "ls src",
            "cat a b",
            "head -50 a",
            "wc -l a",
            "rg foo | head -20",
        ] {
            assert!(read_only_bash(&json!({ "command": command })), "{command}");
        }
        for command in ["echo x > f", "cd src && rg foo", "sed -i s/a/b/ f", "rm f"] {
            assert!(!read_only_bash(&json!({ "command": command })), "{command}");
        }
    }

    #[test]
    fn shared_shell_and_interactive_calls_run_alone() {
        use ToolEffect::*;
        let t = Tools::for_test();
        assert_eq!(t.tool_effect("read", &json!({"path":"a"})), Read);
        assert_eq!(t.tool_effect("bash", &json!({"command":"ls | wc -l"})), Read);
        assert_eq!(t.tool_effect("bash", &json!({"command":"cd src"})), Write);
        for name in ["write", "edit", "todo", "ask", "task", "wait", "yield", "mcp__x__y"] {
            assert_eq!(t.tool_effect(name, &json!({})), Write, "{name}");
        }
    }
}
