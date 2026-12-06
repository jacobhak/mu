//! A working-directory switch: the host moves its own copy of the directory and reloads the context
//! (AGENTS.md, rules, skills, commands, agents) for it.

/// `cwd`: the new directory. Answers `Switched` once the context is loaded.
pub const SET_CWD: &str = "set_cwd";

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Switched {
    /// False when another switch came while this one's context loaded: the newer one wins.
    pub applied: bool,
    /// Project MCP files in the new directory that stay off until trusted.
    pub untrusted_mcp: usize,
    /// Imports the new directory's context files make that are refused until their directory is trusted.
    #[serde(default)]
    pub refused_imports: Vec<super::context::RefusedImport>,
}

/// `partial`: the directory argument of `/cd` typed so far. Answers the directories it can continue to,
/// each as the argument that names it (typed head kept, trailing `/`).
pub const COMPLETE_DIRS: &str = "complete_dirs";
