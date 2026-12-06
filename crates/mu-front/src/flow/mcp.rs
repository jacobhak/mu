//! `/mcp add` and `/mcp import` in the slot: asks the host what is configured and which tokens are set,
//! then drives the wizard, whose answers come from pickers and composer lines. The finished server is
//! written by a call that outlives the flow (`add`), and so is bringing the running servers in line
//! (`apply`, which the typed subcommands use too).

use super::{Args, Effect, Screen, Tag};
use crate::host::decode;
use crate::host::mcp::{Applied, FoundRow, MCP_ADD, MCP_APPLY, MCP_ENV_SET, MCP_SERVERS, McpServers, NewEntry};
use crate::mcp::cmd::Draft;
use crate::mcp::presets::ENV_NAMES;
use crate::mcp::wizard::{Answer, Step, Wizard};
use serde_json::Value;
use std::path::{Path, PathBuf};

const SERVERS: u32 = 1;
const ENV: u32 = 2;

/// The steps of calls no flow owns.
pub const ACCOUNT_STEPS: std::ops::Range<u32> = 30..40;
const ADD: u32 = 30;
const APPLY: u32 = 31;

/// The wizard, once the host has said what it needs to start; until then the flow only waits.
/// While it runs the composer is private: the lines typed are answers, and may be tokens.
pub struct Flow {
    /// Tells a late host reply from the current flow's.
    pub id: u64,
    import: bool,
    cwd: PathBuf,
    found: Vec<FoundRow>,
    wizard: Option<Wizard>,
    /// The composer is masked for the step on show.
    masked: bool,
    ended: bool,
}

impl Flow {
    /// `import` starts at the servers other tools have configured.
    pub fn new(id: u64, import: bool, cwd: &Path) -> Self {
        Self { id, import, cwd: cwd.to_path_buf(), found: Vec::new(), wizard: None, masked: false, ended: false }
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    /// The wizard, once it runs.
    pub fn wizard(&self) -> Option<&Wizard> {
        self.wizard.as_ref()
    }

    /// What the flow leaves when another displaces it: a running wizard gives the composer back.
    pub(super) fn left(&self) -> Vec<Effect> {
        if self.wizard.is_some() { vec![Effect::Unlock] } else { Vec::new() }
    }

    pub(super) fn start(&self) -> Vec<Effect> {
        vec![Effect::HostCall { tag: Tag::owned(self.id, SERVERS), name: MCP_SERVERS, args: Args::of(&true) }]
    }

    pub(super) fn reply(&mut self, tag: Tag, r: Result<Value, String>) -> Vec<Effect> {
        if tag.flow != self.id {
            return Vec::new();
        }
        match tag.step {
            SERVERS => match decode::<McpServers>(r) {
                Err(e) => {
                    self.ended = true;
                    vec![Effect::Error(e)]
                }
                Ok(McpServers { found, .. }) if self.import && found.is_empty() => {
                    self.ended = true;
                    vec![Effect::Notice(
                        "no servers to import: nothing new found in omp, pi, Claude, Codex, Gemini CLI or OpenCode"
                            .into(),
                    )]
                }
                Ok(McpServers { found, .. }) => {
                    self.found = found;
                    let args = Args::of(&ENV_NAMES.to_vec());
                    vec![Effect::HostCall { tag: Tag::owned(self.id, ENV), name: MCP_ENV_SET, args }]
                }
            },
            ENV if self.wizard.is_none() => {
                let set = decode::<Vec<String>>(r).unwrap_or_default();
                let env_set = |n: &str| set.iter().any(|s| s == n);
                let found = std::mem::take(&mut self.found);
                self.wizard = Some(if self.import {
                    Wizard::import(found, &self.cwd, env_set)
                } else {
                    Wizard::new(found, &self.cwd, env_set)
                });
                let mut fx = vec![Effect::Private];
                fx.extend(self.show());
                fx
            }
            _ => Vec::new(),
        }
    }

    /// What the wizard has to say, then its current step.
    fn show(&mut self) -> Vec<Effect> {
        let Some(w) = self.wizard.as_mut() else { return Vec::new() };
        let notes = w.take_notes();
        let step = w.step();
        let mut fx = Vec::new();
        if !notes.is_empty() {
            fx.push(Effect::Notice(notes.join("\n")));
        }
        let secret = matches!(step, Step::Text { secret: true, .. });
        if matches!(step, Step::Pick { .. } | Step::Text { .. }) && secret != self.masked {
            self.masked = secret;
            fx.push(if secret { Effect::Mask } else { Effect::Unmask });
        }
        match step {
            Step::Pick { title, items } => fx.push(Effect::Screen(Screen::McpPick { title, items })),
            Step::Text { prompt, .. } => fx.push(Effect::Prompt(prompt)),
            Step::Done(draft) => {
                self.ended = true;
                fx.push(Effect::Unlock);
                fx.extend(add(draft));
            }
            Step::Cancelled => fx.extend(self.cancel()),
        }
        fx
    }

    fn answer(&mut self, a: Answer) -> Vec<Effect> {
        let Some(w) = self.wizard.as_mut() else { return Vec::new() };
        let mut fx = Vec::new();
        if let Err(e) = w.answer(a) {
            fx.push(Effect::Error(e));
        }
        fx.extend(self.show());
        fx
    }

    /// The row chosen on the wizard's picker, or `None` when it was dismissed.
    pub(super) fn pick(&mut self, row: Option<usize>) -> Vec<Effect> {
        match row {
            Some(i) => self.answer(Answer::Pick(i)),
            None => self.cancel(),
        }
    }

    /// A line typed into the composer; empty takes the step's default.
    pub(super) fn line(&mut self, text: &str) -> Vec<Effect> {
        self.answer(Answer::Text(text.to_string()))
    }

    pub(super) fn cancel(&mut self) -> Vec<Effect> {
        self.ended = true;
        vec![Effect::Unlock, Effect::Notice("cancelled; nothing was added".into())]
    }
}

/// Writes the server to its config file, then brings the running servers in line. An imported server's
/// entry is the host's, named by its row.
pub fn add(d: Draft) -> Vec<Effect> {
    let entry = match d.found {
        Some(row) => NewEntry::Found(row),
        None => NewEntry::Typed(d.entry),
    };
    let args = Args::of(&(d.level, &d.name, entry));
    vec![Effect::HostCall { tag: Tag::unowned(ADD).noted(&d.name), name: MCP_ADD, args }]
}

/// Says `headline`, re-reads the config and brings the running servers in line with it. New and changed
/// servers are connected so their tools are known right away.
pub fn apply(headline: String, show_warnings: bool) -> Vec<Effect> {
    vec![
        Effect::Notice(headline),
        Effect::HostCall { tag: Tag::unowned(APPLY), name: MCP_APPLY, args: Args::of(&show_warnings) },
    ]
}

/// The answer to a call no flow owns; `name` is the server an `add` was made for.
pub(super) fn account_reply(step: u32, name: &str, r: Result<Value, String>) -> Vec<Effect> {
    match step {
        ADD => match decode::<PathBuf>(r) {
            Ok(path) => apply(format!("added mcp:{name} to {}", path.display()), false),
            Err(e) => vec![Effect::Error(e)],
        },
        APPLY => match decode::<Applied>(r) {
            Ok(Applied { lines, refresh }) => {
                let mut fx = vec![Effect::Notice(lines.join("\n"))];
                if refresh {
                    fx.push(Effect::RefreshTools);
                }
                fx
            }
            Err(e) => vec![Effect::Error(e)],
        },
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::FlowSlot;
    use serde_json::json;

    fn call(fx: &[Effect], name: &str) -> (Tag, Value) {
        fx.iter()
            .find_map(|e| match e {
                Effect::HostCall { tag, name: n, args } if *n == name => Some((tag.clone(), args.0.clone())),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {name} call in {fx:?}"))
    }

    fn started(id: u64, import: bool) -> (FlowSlot, Tag) {
        let mut slot = FlowSlot::Idle;
        let fx = slot.begin_mcp(id, import, Path::new("/proj"));
        let (tag, args) = call(&fx, MCP_SERVERS);
        assert_eq!(args, json!(true));
        assert_eq!(fx.len(), 1, "nothing is locked while the host is asked");
        (slot, tag)
    }

    fn found() -> FoundRow {
        FoundRow {
            tool: "Codex".into(),
            name: "api".into(),
            kind: "http".into(),
            target: "https://h".into(),
            secrets: 0,
        }
    }

    fn servers(found: Vec<FoundRow>) -> Result<Value, String> {
        Ok(serde_json::to_value(McpServers { found, ..Default::default() }).unwrap())
    }

    /// Both questions answered: the wizard runs and shows its first step.
    fn running(slot: &mut FlowSlot, tag: Tag, found: Vec<FoundRow>) -> Vec<Effect> {
        let fx = slot.reply(tag, servers(found));
        let (tag, args) = call(&fx, MCP_ENV_SET);
        assert_eq!(args, json!(ENV_NAMES));
        slot.reply(tag, Ok(json!([])))
    }

    #[test]
    fn the_wizard_starts_when_the_host_has_answered_both_questions() {
        let (mut slot, tag) = started(1, false);
        assert!(slot.mcp_wizard().is_none());
        let fx = running(&mut slot, tag, vec![]);
        let [Effect::Private, Effect::Screen(Screen::McpPick { title, items })] = fx.as_slice() else {
            panic!("{fx:?}")
        };
        assert_eq!(title, "Add an MCP server");
        assert_eq!(items.len(), 3, "popular, command and url: nothing was discovered");
        assert!(slot.mcp_wizard().is_some());
    }

    #[test]
    fn an_import_with_nothing_to_import_says_so_and_ends() {
        let (mut slot, tag) = started(1, true);
        let fx = slot.reply(tag, servers(vec![]));
        assert!(matches!(fx.as_slice(), [Effect::Notice(t)] if t.starts_with("no servers to import")));
        assert!(slot.mcp().is_none());
    }

    #[test]
    fn an_import_starts_at_the_discovered_servers() {
        let (mut slot, tag) = started(1, true);
        let fx = running(&mut slot, tag, vec![found()]);
        assert!(matches!(&fx[1], Effect::Screen(Screen::McpPick { title, .. }) if title == "Import a server"));
    }

    #[test]
    fn an_import_names_its_row_and_sends_no_entry() {
        let (mut slot, tag) = started(1, true);
        running(&mut slot, tag, vec![found()]);
        slot.mcp_pick(Some(0));
        slot.mcp_pick(Some(0));
        slot.mcp_line("");
        let fx = slot.mcp_pick(Some(0));
        let (_, args) = call(&fx, MCP_ADD);
        assert_eq!(args[1], json!("api"));
        assert_eq!(args[2], json!({"Found": 0}));
    }

    #[test]
    fn a_failed_server_list_ends_the_flow_with_the_error() {
        let (mut slot, tag) = started(1, false);
        assert_eq!(slot.reply(tag, Err("down".into())), [Effect::Error("down".into())]);
        assert!(slot.mcp().is_none());
    }

    #[test]
    fn late_replies_of_a_displaced_flow_are_dropped() {
        let (mut slot, tag) = started(1, false);
        assert!(slot.put(FlowSlot::Idle).is_empty(), "a flow that has not started leaves nothing to undo");
        assert!(slot.reply(tag, servers(vec![])).is_empty());
        assert!(slot.mcp().is_none());

        let (mut slot, tag) = started(2, false);
        let fx = slot.reply(tag.clone(), servers(vec![]));
        let (env, _) = call(&fx, MCP_ENV_SET);
        slot.put(FlowSlot::Idle);
        assert!(slot.reply(env, Ok(json!([]))).is_empty());
        assert!(slot.mcp_wizard().is_none());

        let (mut slot, tag) = started(3, false);
        assert!(slot.reply(Tag::owned(4, SERVERS), servers(vec![])).is_empty());
        assert!(slot.mcp().is_some_and(|f| f.id == 3));
        assert!(!slot.reply(tag, servers(vec![])).is_empty());
    }

    #[test]
    fn displacing_a_running_wizard_gives_the_composer_back() {
        let (mut slot, tag) = started(1, false);
        running(&mut slot, tag, vec![]);
        assert_eq!(slot.put(FlowSlot::Idle), [Effect::Unlock]);
    }

    #[test]
    fn a_text_step_asks_for_a_line_and_an_empty_one_takes_the_default() {
        let (mut slot, tag) = started(1, false);
        running(&mut slot, tag, vec![]);
        // Source: popular, command, url; take the command.
        slot.mcp_pick(Some(1));
        let fx = slot.mcp_line("npx -y srv");
        assert!(
            matches!(fx.as_slice(), [Effect::Mask, Effect::Prompt(p)] if p.starts_with("Environment")),
            "environment values are secret: {fx:?}"
        );
        let fx = slot.mcp_line("");
        assert!(
            matches!(fx.as_slice(), [Effect::Unmask, Effect::Screen(Screen::McpPick { title, .. })] if title == "Save to")
        );
    }

    #[test]
    fn a_bad_answer_is_reported_and_the_step_stays() {
        let (mut slot, tag) = started(1, false);
        running(&mut slot, tag, vec![]);
        slot.mcp_pick(Some(1));
        let fx = slot.mcp_line("");
        assert_eq!(fx[0], Effect::Error("a command is required".into()));
        assert!(matches!(fx[1], Effect::Prompt(_)));
    }

    #[test]
    fn a_finished_wizard_unlocks_and_writes_the_server_then_applies() {
        let (mut slot, tag) = started(1, false);
        running(&mut slot, tag, vec![]);
        slot.mcp_pick(Some(1));
        slot.mcp_line("npx -y srv");
        slot.mcp_line("");
        slot.mcp_pick(Some(1));
        slot.mcp_line("");
        let fx = slot.mcp_pick(Some(0));
        assert!(matches!(fx.last(), Some(Effect::HostCall { name, .. }) if *name == MCP_ADD), "{fx:?}");
        assert!(fx.contains(&Effect::Unlock));
        assert!(slot.mcp().is_none());
        let (tag, args) = call(&fx, MCP_ADD);
        assert_eq!(args[0], json!("Project"));
        assert_eq!(args[1], json!("npx"), "the name defaults to the command's");
        let fx = slot.reply(tag, Ok(json!("/proj/.omp/mcp.json")));
        assert_eq!(fx[0], Effect::Notice("added mcp:npx to /proj/.omp/mcp.json".into()));
        let (tag, args) = call(&fx, MCP_APPLY);
        assert_eq!(args, json!(false));
        let fx = slot.reply(tag.clone(), Ok(json!({"lines": ["a", "b"], "refresh": true})));
        assert_eq!(fx, [Effect::Notice("a\nb".into()), Effect::RefreshTools]);
        let fx = slot.reply(tag, Ok(json!({"lines": ["same"], "refresh": false})));
        assert_eq!(fx, [Effect::Notice("same".into())]);
    }

    #[test]
    fn cancelling_clears_the_composer_and_says_nothing_was_added() {
        let (mut slot, tag) = started(1, false);
        running(&mut slot, tag, vec![]);
        let fx = slot.mcp_cancel();
        assert_eq!(fx, [Effect::Unlock, Effect::Notice("cancelled; nothing was added".into())]);
        assert!(slot.mcp().is_none());
        let (mut slot, tag) = started(2, false);
        running(&mut slot, tag, vec![]);
        assert_eq!(slot.mcp_pick(None).len(), 2, "a dismissed picker cancels");
    }

    #[test]
    fn a_failed_write_or_apply_is_an_error() {
        let fx = add(Draft { level: mu_base::mcp::Level::User, name: "s".into(), entry: json!({}), found: None });
        let (tag, _) = call(&fx, MCP_ADD);
        let mut slot = FlowSlot::Idle;
        assert_eq!(slot.reply(tag, Err("read-only".into())), [Effect::Error("read-only".into())]);
        let fx = apply("x".into(), true);
        let (tag, _) = call(&fx, MCP_APPLY);
        assert_eq!(slot.reply(tag, Err("boom".into())), [Effect::Error("boom".into())]);
    }
}
