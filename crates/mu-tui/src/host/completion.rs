//! The composer's completion list, skills and user commands, and the plugin list: what comes from the
//! host's context and plugins.

use super::local::{Local, Registry};
use super::{Answer, pending, ready};
use crate::app::{command_entries, custom_completion_ids, is_builtin};
use std::rc::Rc;
use std::time::Duration;

pub use mu_front::host::completion::{
    COMPLETIONS, Completions, EXPAND, Expanded, GHOST, OBSERVE, PLUGINS, PluginRow, SKILLS, SkillRow,
};

pub(super) fn register(r: &mut Registry) {
    r.add(COMPLETIONS, completions);
    r.add(EXPAND, expand);
    r.add(SKILLS, skills);
    r.add(PLUGINS, plugins);
    r.add(OBSERVE, observe);
    r.add(GHOST, ghost);
}

/// `{text, assistant}`: the ghost text the prediction plugin suggests, empty when it has none or is
/// slow (it gets 300 ms).
fn ghost(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    pending(args, |(text, assistant): (String, String)| {
        let params = serde_json::json!({
            "text": text,
            "cwd": l.cwd(),
            "assistant": assistant,
            "threshold": l.providers.cfg().mu.predict.threshold,
        });
        let plugins = l.plugins.clone();
        async move {
            Ok(plugins
                .request("predict", "predict/complete", params, Duration::from_millis(300))
                .await
                .ok()
                .and_then(|v| v["ghost"].as_str().map(String::from))
                .unwrap_or_default())
        }
    })
}

fn completions(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(): ()| {
        let (ids, error) = match custom_completion_ids(&l.providers) {
            Ok(ids) => (ids, None),
            Err(e) => (Vec::new(), Some(e)),
        };
        Ok(Completions { entries: command_entries(&l.ctx(), &l.providers.cfg(), &ids), error })
    })
}

/// `{name, arg}`: a skill (`skill:<name>`) or a user command, expanded to the prompt text it sends.
fn expand(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(name, arg): (String, String)| {
        let ctx = l.ctx();
        Ok(if let Some(sk) = name.strip_prefix("skill:") {
            match ctx.skill_prompt(sk, &arg) {
                Some(p) => Expanded::Prompt(p),
                None => Expanded::UnknownSkill,
            }
        } else if ctx.modes.iter().any(|m| m.command && m.name == name && !is_builtin(&name)) {
            let prompt = (!arg.is_empty()).then(|| arg.clone());
            Expanded::Mode { name, prompt }
        } else if let Some(c) = ctx.commands.iter().find(|c| c.name == name) {
            Expanded::Prompt(c.expand(&arg))
        } else {
            Expanded::UnknownCommand
        })
    })
}

fn skills(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(): ()| {
        let cwd = l.cwd();
        Ok(l.ctx()
            .skills
            .iter()
            .map(|s| SkillRow {
                name: mu_base::secrets::redact(&s.name, &cwd).text,
                hidden: s.hidden,
                description: mu_base::secrets::redact(&s.description, &cwd).text,
            })
            .collect::<Vec<_>>())
    })
}

fn plugins(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(): ()| {
        let cwd = l.cwd();
        let safe = |text: &str| mu_base::secrets::redact(text, &cwd).text;
        Ok(l.plugins
            .status()
            .into_iter()
            .map(|(name, label, running, extra)| PluginRow {
                name: safe(&name),
                label: safe(&label),
                running,
                extra: safe(&extra),
            })
            .collect::<Vec<_>>())
    })
}

/// Tells the prediction plugin about a prompt that was sent (when prediction is on).
fn observe(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |text: String| {
        if l.providers.cfg().mu.predict.enabled {
            let params = serde_json::json!({ "text": text, "cwd": l.cwd() });
            let plugins = l.plugins.clone();
            tokio::task::spawn_local(async move {
                let _ = plugins.request("predict", "predict/observe", params, Duration::from_secs(2)).await;
            });
        }
        Ok(())
    })
}
