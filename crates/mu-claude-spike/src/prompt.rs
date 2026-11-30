//! mu's own system prompt, reshaped for Claude Code: the per-run `<workstation>` block (date, model,
//! cwd) moves behind `__SYSTEM_PROMPT_DYNAMIC_BOUNDARY__` so the rest can be cached across sessions.
use anyhow::{Result, bail};
use mu_agent::prompt::{PromptInput, system_prompt};
use std::collections::BTreeMap;
use std::path::Path;

pub const BOUNDARY: &str = "__SYSTEM_PROMPT_DYNAMIC_BOUNDARY__";

const MCP_NOTE: &str = "mu's tools are served over MCP: `read` is `mcp__mu__read`, `grep` is `mcp__mu__grep`, `glob` is `mcp__mu__glob`, `bash` is `mcp__mu__bash`.";

pub fn build(cwd: &Path, model: &str, marker: bool, tail: &str) -> Result<String> {
    let cfgs = mu_base::config::Configs::load();
    let _ = mu_base::secrets::configure(cfgs.mu.secrets.env.clone());
    let _ = mu_tools::tools::edit::set_mode(&cfgs.mu.edit.mode);
    let ctx = mu_tools::context::Context::load_for(cwd, &cfgs);
    let plugin_ctx = BTreeMap::new();
    let p = system_prompt(&PromptInput {
        model,
        cwd,
        ctx: &ctx,
        mode: None,
        subagent: false,
        ask: false,
        task: false,
        roles: &[],
        agent_prompt: None,
        plugin_ctx: &plugin_ctx,
        mcp_instructions: None,
        hashline: mu_tools::tools::edit::is_hashline(),
        jobs: false,
        bash: true,
    });
    let p = mu_base::secrets::redact(&p, cwd).text;
    assemble(&p, marker, tail)
}

fn assemble(p: &str, marker: bool, tail: &str) -> Result<String> {
    let (Some(start), Some(close)) = (p.find("<workstation>"), p.find("</workstation>")) else {
        bail!("workstation block not found in mu's prompt");
    };
    let mut end = close + "</workstation>".len();
    if p[end..].starts_with('\n') {
        end += 1;
    }
    let block = format!("{}\n", p[start..end].trim_end());
    let static_part = format!("{}{}", &p[..start], &p[end..]);
    let static_part = format!("{}\n\n{MCP_NOTE}", static_part.trim_end());
    let sep = if marker { format!("\n{BOUNDARY}\n") } else { "\n".to_string() };
    Ok(format!("{static_part}{sep}{block}{tail}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workstation_moves_behind_the_marker() {
        let p = "head\n\n<workstation>\n- Date: x\n</workstation>\n\n# Tail\nrest\n";
        let out = assemble(p, true, "T").expect("assembled");
        let (stat, dynamic) = out.split_once(BOUNDARY).expect("marker");
        assert!(stat.contains("head") && stat.contains("# Tail") && !stat.contains("<workstation>"));
        assert!(dynamic.contains("<workstation>") && dynamic.ends_with("T"));
        assert!(!assemble(p, false, "").expect("assembled").contains(BOUNDARY));
        assert!(assemble("none", true, "").is_err());
    }
}
