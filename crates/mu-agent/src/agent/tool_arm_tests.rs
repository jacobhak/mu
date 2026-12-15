//! The `[experiment] tools` A/B test: what each arm offers and says, and how a session keeps its arm.

use super::*;
use crate::agent::RunConfig;
use crate::testing::{agent_run, assistant};
use mu_base::config::{Configs, ToolArm, ToolsExperiment};
use mu_testutil::block_on_local as run;

fn cfg(tools: ToolsExperiment) -> Configs {
    let mut c = Configs::default();
    c.mu.experiment.tools = tools;
    c
}

fn reply() -> Result<Message, ProviderError> {
    Ok(assistant(vec![Block::text("ok")], StopReason::Stop))
}

fn names(a: &Agent) -> Vec<String> {
    a.tool_defs().into_iter().map(|d| d.name).collect()
}

const PLACEHOLDERS: [&str; 10] = [
    "{tool_rules}",
    "{edit_rule}",
    "{change_rule}",
    "{mu_docs_search}",
    "{scout_shell}",
    "{scout_tools}",
    "{scout_locate}",
    "{task_investigate}",
    "{task_change}",
    "{review_scouts}",
];

fn scout_run(parent_arm: Option<Option<ToolArm>>) -> RunConfig {
    let def = mu_tools::context::builtin_agent(mu_tools::context::SCOUT).unwrap();
    RunConfig {
        subagent: true,
        allow: def.tools.clone(),
        agent_prompt: Some(def.prompt.clone()),
        parent_arm,
        ..Default::default()
    }
}

#[test]
fn the_shell_arm_drops_grep_glob_and_write_and_says_to_use_the_shell() {
    run(async {
        let (mut a, _rx) = agent_run(vec![], cfg(ToolsExperiment::Shell), RunConfig::default());
        let tools = names(&a);
        for gone in ["grep", "glob", "write"] {
            assert!(!tools.iter().any(|t| t == gone), "{gone} offered: {tools:?}");
        }
        for kept in ["read", "edit", "bash"] {
            assert!(tools.iter().any(|t| t == kept), "{kept} missing: {tools:?}");
        }
        let sp = a.system();
        assert!(sp.contains("through `bash` (`rg`, `fd`") && sp.contains("quoted heredoc"), "{sp}");
        assert!(!sp.contains("NEVER shell `grep`") && !sp.contains("NEVER `cat`"), "{sp}");
        assert!(PLACEHOLDERS.iter().all(|p| !sp.contains(p)), "{sp}");
        let task = a.tool_defs().into_iter().find(|d| d.name == "task").unwrap();
        assert!(
            task.description.contains("`scout`: read-only (read, a read-only `bash`, web)"),
            "{}",
            task.description
        );
        for d in a.tool_defs() {
            for gone in ["`grep`", "`glob`", "`write`"] {
                assert!(!d.description.contains(gone), "{} names {gone}: {}", d.name, d.description);
            }
        }
        let missing = format!("[{}/no-such-file#0000]\nPUT 1:\n+x\n", std::env::temp_dir().display());
        let out = a.run_tool("e1", "edit", json!({"input": missing}), &CancellationToken::new()).await;
        assert!(
            out.is_error
                && out.text.contains(mu_tools::tools::edit::SHELL_ARM_NEW_FILE)
                && !out.text.contains("write tool"),
            "{}",
            out.text
        );
        let out = a.run_tool("g1", "grep", json!({"pattern": "x"}), &CancellationToken::new()).await;
        assert!(out.is_error && out.text.contains("not available"), "{}", out.text);
    });
}

#[test]
fn the_control_arm_and_no_experiment_keep_the_usual_tools_and_rules() {
    run(async {
        for tools in [ToolsExperiment::Control, ToolsExperiment::Off] {
            let (a, _rx) = agent_run(vec![], cfg(tools), RunConfig::default());
            let names = names(&a);
            assert!(["grep", "glob", "write"].iter().all(|t| names.iter().any(|n| n == t)), "{names:?}");
            let sp = a.system();
            assert!(sp.contains("NEVER shell `grep`/`rg`") && sp.contains("`grep` and `glob` search `mu://`"), "{sp}");
            assert!(PLACEHOLDERS.iter().all(|p| !sp.contains(p)), "{sp}");
        }
    });
}

#[test]
fn a_new_session_records_its_arm_and_a_resume_keeps_it() {
    run(async {
        let (mut a, _rx) = agent_run(vec![reply()], cfg(ToolsExperiment::Shell), RunConfig::default());
        a.turn(Some("hi".to_string().into())).await;
        let path = a.session.as_ref().unwrap().path.clone();
        let file = std::fs::read_to_string(&path).unwrap();
        assert!(file.contains(r#""customType":"tool_experiment","data":{"arm":"shell"}"#), "{file}");
        a.end_session().await;
        drop(a);

        let (mut b, _rx) = agent_run(vec![], cfg(ToolsExperiment::Control), RunConfig::default());
        assert!(b.load_session(&path).await);
        assert_eq!(b.tools.tool_arm.get(), Some(ToolArm::Shell), "the stored arm wins over a new pick");
        b.end_session().await;
        drop(b);

        let (mut c, _rx) = agent_run(vec![], cfg(ToolsExperiment::Off), RunConfig::default());
        assert!(c.load_session(&path).await);
        assert_eq!(c.tools.tool_arm.get(), None, "turning the experiment off takes every session out of it");
    });
}

#[test]
fn a_session_outside_the_experiment_records_nothing() {
    run(async {
        let (mut a, _rx) = agent_run(vec![reply()], cfg(ToolsExperiment::Off), RunConfig::default());
        a.turn(Some("hi".to_string().into())).await;
        let file = std::fs::read_to_string(&a.session.as_ref().unwrap().path).unwrap();
        assert!(!file.contains("tool_experiment"), "{file}");
    });
}

#[test]
fn a_scout_in_the_shell_arm_searches_with_a_read_only_bash() {
    run(async {
        let (mut a, _rx) = agent_run(vec![], cfg(ToolsExperiment::Off), scout_run(Some(Some(ToolArm::Shell))));
        let tools = names(&a);
        assert!(tools.iter().any(|t| t == "bash"), "{tools:?}");
        assert!(!tools.iter().any(|t| t == "grep" || t == "glob"), "{tools:?}");
        let sp = a.system();
        assert!(sp.contains("Your `bash` runs only read-only commands") && sp.contains("`rg` for names"), "{sp}");
        assert!(PLACEHOLDERS.iter().all(|p| !sp.contains(p)), "{sp}");

        let cancel = CancellationToken::new();
        let ls = a.run_tool("b1", "bash", json!({"command": "ls"}), &cancel).await;
        assert!(!ls.is_error && !ls.text.contains("read-only"), "{}", ls.text);
        let write = a.run_tool("b2", "bash", json!({"command": "echo x > f"}), &cancel).await;
        assert!(write.is_error && write.text.contains("runs only read-only commands"), "{}", write.text);
    });
}

#[test]
fn a_subagent_takes_its_parents_arm_over_the_config() {
    run(async {
        let (a, _rx) = agent_run(vec![], cfg(ToolsExperiment::Shell), scout_run(Some(None)));
        assert_eq!(a.tools.tool_arm.get(), None);
        let tools = names(&a);
        assert!(tools.iter().any(|t| t == "grep") && !tools.iter().any(|t| t == "bash"), "{tools:?}");
        let sp = a.system();
        assert!(sp.contains("this run has no shell") && sp.contains("`grep` for names"), "{sp}");

        let (b, _rx) = agent_run(vec![], cfg(ToolsExperiment::Off), scout_run(Some(Some(ToolArm::Control))));
        assert_eq!(b.tools.tool_arm.get(), Some(ToolArm::Control));
    });
}

#[test]
fn a_worker_in_the_shell_arm_creates_files_through_the_shell() {
    run(async {
        let def = mu_tools::context::builtin_agent(mu_tools::context::TASK).unwrap();
        let run_cfg = RunConfig {
            subagent: true,
            agent_prompt: Some(def.prompt.clone()),
            parent_arm: Some(Some(ToolArm::Shell)),
            ..Default::default()
        };
        let (a, _rx) = agent_run(vec![], cfg(ToolsExperiment::Off), run_cfg);
        let sp = a.system();
        assert!(sp.contains("create a file or replace one completely with a quoted heredoc"), "{sp}");
        assert!(!sp.contains("`grep`, `glob` and `read` the code"), "{sp}");
        assert!(PLACEHOLDERS.iter().all(|p| !sp.contains(p)), "{sp}");
    });
}

#[test]
fn the_review_lead_is_told_what_its_scouts_can_run() {
    run(async {
        let def = mu_tools::context::builtin_agent(mu_tools::context::REVIEW_LEAD).unwrap();
        for (arm, says) in
            [(ToolArm::Control, "they have no shell"), (ToolArm::Shell, "their shell runs only read-only commands")]
        {
            let run_cfg = RunConfig {
                subagent: true,
                allow: def.tools.clone(),
                agent_prompt: Some(def.prompt.clone()),
                parent_arm: Some(Some(arm)),
                ..Default::default()
            };
            let (a, _rx) = agent_run(vec![], cfg(ToolsExperiment::Off), run_cfg);
            let sp = a.system();
            assert!(sp.contains(says), "{sp}");
            assert!(PLACEHOLDERS.iter().all(|p| !sp.contains(p)), "{sp}");
        }
    });
}
