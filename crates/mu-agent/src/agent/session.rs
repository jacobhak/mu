use super::*;
use mu_session::session::format::{self, Loaded};
use mu_session::session::inbox;

/// Why a session file is being opened.
#[derive(Clone, Copy)]
pub(super) enum Reopen {
    /// Another session, or this one again, that the screen does not show.
    Resume,
    /// Another session whose stored conversation the screen already shows.
    Claim,
    /// A copy of the conversation on screen.
    Fork,
    /// The conversation on screen, cut back.
    Rewind,
}

fn store_pastes(
    input: &mut UserInput,
    threshold: usize,
    root: &Path,
    redact: impl Fn(&str) -> String,
) -> std::io::Result<()> {
    if !input.valid_paste_ranges() {
        return Err(std::io::Error::other("invalid paste ranges"));
    }
    let mut previous = 0;
    let mut output = String::new();
    let mut written = Vec::new();
    for span in std::mem::take(&mut input.pasted) {
        let body = &input.text[span.clone()];
        let lines = body.lines().count();
        if threshold == 0 || lines <= threshold {
            continue;
        }
        let name = format!("pastes/{}.txt", uuid::Uuid::new_v4());
        let path = root.join(&name);
        if let Err(e) = mu_common::fs::write_private(&path, redact(body).as_bytes()) {
            let _ = std::fs::remove_file(path);
            for path in written {
                let _ = std::fs::remove_file(path);
            }
            return Err(e);
        }
        written.push(path);
        output.push_str(&input.text[previous..span.start]);
        output.push_str(&format!("[Pasted text, {lines} lines: local://{name}]"));
        previous = span.end;
    }
    if previous != 0 {
        output.push_str(&input.text[previous..]);
        input.text = output;
    }
    Ok(())
}

#[cfg(test)]
mod paste_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn only_pastes_over_the_threshold_move_to_private_files() {
        let root = crate::testing::tmp_dir().join("local");
        let body = "λ\nβ\nsecret\n";
        let mut input = UserInput::from(format!("keep this\n\nsmall\n\n{body}\n\nand this"));
        let small = input.text.find("small").unwrap();
        let start = input.text.find(body).unwrap();
        input.pasted = vec![small..small + 5, start..start + body.len()];
        let original = input.clone();
        store_pastes(&mut input, 0, &root, str::to_owned).unwrap();
        assert_eq!(input.text, original.text);
        assert!(!root.exists());

        input = original;
        store_pastes(&mut input, 2, &root, |s| s.replace("secret", "[redacted]")).unwrap();
        let directory = root.join("pastes");
        let path = std::fs::read_dir(&directory).unwrap().next().unwrap().unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        assert_eq!(
            input.text,
            format!("keep this\n\nsmall\n\n[Pasted text, 3 lines: local://pastes/{name}]\n\nand this")
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "λ\nβ\n[redacted]\n");
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(directory.metadata().unwrap().permissions().mode() & 0o777, 0o700);
    }

    #[test]
    fn a_malformed_byte_range_cannot_write_a_file() {
        let root = crate::testing::tmp_dir().join("local");
        let mut input = UserInput::from("λ\nsecond");
        input.pasted.push(1..input.text.len());
        assert!(store_pastes(&mut input, 1, &root, str::to_owned).is_err());
        assert!(!root.exists());
    }
}

impl Agent {
    pub fn session_id(&self) -> String {
        self.session.as_ref().map(|s| s.id()).unwrap_or_default()
    }

    /// Makes sure a session file exists. `false` (with an error shown) when it cannot be created.
    pub(super) async fn ensure_session(&mut self) -> bool {
        if self.session.is_some() {
            return true;
        }
        match SessionFile::create(&self.cwd, self.run.parent_session.as_deref()) {
            Ok(mut s) => {
                self.attach_error_sink(&mut s);
                s.model_change(&self.model.model.id);
                s.custom("model_chain", json!(self.model.chain));
                for id in &self.model.max_context_models {
                    s.context_limit_change(id, true);
                }
                s.thinking_change(self.model.thinking.as_str(), self.model.thinking_source.name());
                if let Some(arm) = self.tools.tool_arm.get() {
                    s.custom(mu_session::session::file::TOOL_ARM, json!({"arm": arm.as_str()}));
                }
                self.session = Some(s);
                self.attach_lifecycle(true);
                self.tools.set_session(&self.session_id(), self.session.as_ref().map(|s| s.path.clone()));
                self.sync_pr_meta();
                self.sync_plugin_session();
                self.session_start_hook().await;
                true
            }
            Err(e) => {
                self.error(format!("{}: {e}", mu_base::events::SESSION_CREATE_FAILED));
                false
            }
        }
    }

    fn attach_lifecycle(&self, created: bool) {
        // A subagent's session is part of its parent's, never an item of its own.
        let Some(session) = self.session.as_ref().filter(|_| !self.run.subagent) else { return };
        if let Err(e) = self.lifecycle.attach(session, created) {
            self.notice(format!("session state is unavailable: {e}"));
        }
    }

    /// A user message reached the conversation: an earlier "done" no longer holds, and a trusted
    /// invocation lets this work archive itself. Only the host's own files decide that.
    pub(super) fn user_input_delivered(&mut self, input: &UserInput) {
        self.lifecycle.tool_called();
        let Some(command) = input.command.as_deref().filter(|_| self.lifecycle.tool_available()) else { return };
        // Newer input already waiting supersedes this one.
        let superseded = {
            let inbox = self.ports.inbox.borrow();
            !inbox.steer.is_empty() || !inbox.follow_up.is_empty()
        };
        let cfg = self.ports.providers.cfg();
        if !superseded && mu_tools::context::invocation_grants_archive(&self.cwd, &cfg, command, &input.text) {
            // Refused only without current work, and then there is nothing to grant.
            let _ = self.lifecycle.grant();
        }
    }

    /// Records the turn's input. `false` (with an error shown) when nothing may run.
    pub(super) fn admit(&self) -> bool {
        // The record may have been repaired since.
        if self.lifecycle.unavailable() {
            self.attach_lifecycle(false);
        }
        match self.lifecycle.admit() {
            Ok(()) => true,
            Err(e) => {
                self.error(format!("message not sent: cannot save the session state: {e}"));
                false
            }
        }
    }

    /// Saves large pasted blocks on the agent's host, before the prompt reaches history or a model.
    pub(super) fn prepare_pastes(&mut self, input: &mut UserInput) -> bool {
        let threshold = self.ports.providers.cfg().mu.paste.auto_file_threshold;
        let root = self.tools.local_root();
        match store_pastes(input, threshold, &root, |body| secrets::redact(body, &self.cwd).text) {
            Ok(()) => true,
            Err(e) => {
                self.error(format!("message not sent: cannot save the paste on this host: {e}"));
                false
            }
        }
    }

    /// Session write errors reach the user as error events.
    fn attach_error_sink(&self, s: &mut SessionFile) {
        let tx = self.ports.events.clone();
        s.on_error = Some(Box::new(move |m| {
            let _ = tx.send(AgentEvent::Error(m));
        }));
    }

    pub(super) fn sync_plugin_session(&self) {
        self.ports.plugins.set_session(InitParams {
            cwd: self.cwd.to_string_lossy().into(),
            session_id: self.session_id(),
            session_file: self.session.as_ref().map(|s| s.path.to_string_lossy().into()),
            subagent: self.run.subagent,
        });
    }

    pub(super) async fn session_start_hook(&mut self) {
        let res = self.ports.plugins.hook("session_start", json!({"resumed": self.resumed})).await;
        self.apply_plugin_context(res);
    }

    /// `null`/absent keeps the previous context, `""` clears it.
    pub(super) fn apply_plugin_context(&mut self, results: Vec<(String, Value)>) {
        for (plugin, v) in results {
            let Some(ctx) = v["context"].as_str() else { continue };
            let r = secrets::redact(ctx, &self.cwd);
            let ctx = r.text.as_str();
            let changed = match self.plugin_ctx.get(&plugin) {
                Some(old) => old != ctx,
                None => !ctx.is_empty(),
            };
            if !changed {
                continue;
            }
            self.log_redaction(&format!("plugin:{plugin}"), &r.hits);
            if ctx.is_empty() {
                self.plugin_ctx.remove(&plugin);
            } else {
                self.plugin_ctx.insert(plugin.clone(), ctx.into());
            }
            if let Some(s) = self.session.as_mut() {
                s.custom("plugin_context", json!({"plugin": plugin, "context": ctx}));
            }
        }
    }

    pub(super) fn continue_with(&mut self, sel: &str) {
        let before = self.model.model.id.clone();
        self.set_model(sel);
        if self.model.model.id != before {
            self.notice(format!("continuing with {sel}: {}", self.model.model.id));
        }
    }

    pub(super) fn reset_conversation(&mut self) {
        self.drop_claude();
        self.claude_checkpoint = None;
        self.drop_antigravity();
        self.antigravity_checkpoint = None;
        self.drop_codex();
        self.codex_checkpoint = None;
        self.lifecycle.close();
        self.session = None;
        self.sync_pr_meta();
        if self.model.max_context_models.remove(&self.model.model.id) {
            self.refresh_model_meta();
        }
        self.model.max_context_models.clear();
        self.messages.clear();
        self.mail.seen.clear();
        self.mail.announced.clear();
        self.plugin_ctx.clear();
        self.plan.review_base = None;
        self.title.text = None;
        self.user_turn = 0;
        self.costs.cost.reset();
        self.turn_msgs.clear();
        self.usage_tally = Default::default();
        self.compaction.state = None;
        self.compaction.fresh_from = 0;
        self.compaction.since = 0;
        self.title.requested = false;
        self.title.cancel.cancel();
        self.title.cancel = CancellationToken::new();
        self.plan.mode = None;
        self.plan.exec_plan = None;
        self.plan.stored_plan = None;
        self.resumed = false;
        self.tools.tool_arm.set(new_tool_arm(&self.run, &self.ports.providers.cfg()));
        self.tools.set_todo(Vec::new());
        self.emit(AgentEvent::Todo(self.tools.todo_json()));
    }

    pub(super) async fn new_conversation(&mut self, restore_cwd: bool, notice: impl Into<String>) {
        self.end_session().await;
        self.reset_conversation();
        if restore_cwd {
            self.restore_origin_cwd().await;
        }
        self.emit_status();
        self.notice(notice);
    }

    pub(super) async fn end_session(&mut self) {
        self.shutdown_claude().await;
        self.shutdown_antigravity().await;
        self.shutdown_codex().await;
        if let Some(jobs) = &self.tools.jobs {
            jobs.clear();
        }
        if self.session.is_some() {
            self.ports.plugins.hook("session_end", json!({})).await;
            // plugins re-initialize with the next session's id on next use
            self.ports.plugins.shutdown_all().await;
        }
    }

    /// Loads `path`, applying its model/thinking unless pinned by the command line.
    /// Re-emits the loaded conversation as UI events so a resumed session shows its history.
    pub(super) fn replay_history(&self) {
        let messages = self.messages.to_vec();
        let usage = history_extras(&messages, self.ports.providers.cfg().mu.display.usage.shown());
        for e in events_of(&messages, None, usage) {
            self.emit(e);
        }
    }

    /// `false` (with an error shown) when the session could not be loaded or opened.
    pub(crate) async fn load_session(&mut self, path: &Path) -> bool {
        self.reopen(path, Reopen::Resume).await
    }

    /// Takes the stored session at `path` to send `input` there. `None`, with the error shown, when
    /// nothing may be sent.
    pub(super) async fn claim(&mut self, path: &Path, mut input: UserInput) -> Option<UserInput> {
        if !self.reopen(path, Reopen::Claim).await {
            return None;
        }
        let ready = if self.model.model.is_unselected() {
            self.error("no model chosen: sign in with /login if you have not, then pick one with /model");
            false
        } else {
            // Pastes first: a failure to save them leaves membership unchanged.
            (input.pasted.is_empty() || self.prepare_pastes(&mut input)) && self.admit()
        };
        if !ready {
            self.end_session().await;
            self.reset_conversation();
            self.restore_origin_cwd().await;
            self.emit_status();
            return None;
        }
        Some(input)
    }

    /// Switches to the session file at `path`, whatever brought it about. The conversation is
    /// replayed to the front end only when it is not already on screen.
    pub(super) async fn reopen(&mut self, path: &Path, how: Reopen) -> bool {
        let loaded = match format::load(path) {
            Ok(l) => l,
            Err(e) => {
                self.error(e.to_string());
                return false;
            }
        };
        // Where the active branch last worked, else where the session started.
        let dir = loaded.cwd.clone().or_else(|| mu_session::session::list::header_cwd(path));
        // A message sent from a stored conversation must not run anywhere else.
        if matches!(how, Reopen::Claim)
            && let Some(dir) = dir.as_ref().filter(|d| !d.is_dir())
        {
            self.error(format!("message not sent: the session's directory {} no longer exists", dir.display()));
            return false;
        }
        // The current session is let go only once the new handle is open: a failure leaves it
        // (and the conversation on screen) as it was.
        let same = self.session.as_ref().is_some_and(|c| c.path == path);
        let opened = match self.session.as_mut().filter(|_| same) {
            // The new handle needs the lock the old one holds on this same file.
            Some(old) => old.reopen(),
            None => SessionFile::open_append(path),
        };
        let mut s = match opened {
            Ok(mut s) => {
                self.attach_error_sink(&mut s);
                s
            }
            Err(e) => {
                self.error(e.to_string());
                return false;
            }
        };
        if same {
            // `end_session` runs the hooks of the session held in `self.session`.
            let old = self.session.replace(s);
            self.end_session().await;
            drop(old);
            let Some(held) = self.session.take() else { return false };
            s = held;
        } else {
            self.end_session().await;
        }
        if !loaded.warnings.is_empty() {
            self.notice(format!("session repaired on load: {}", loaded.warnings.join("; ")));
        }
        self.reset_conversation();
        let stored_mode = loaded.mode.as_ref().filter(|(m, _)| m != "none").cloned();
        self.model.max_context_models.clone_from(&loaded.max_context_models);
        // A prompt queued behind Resume can otherwise compact against the account default before discovery finishes.
        if self.model.max_context_models.iter().any(|id| id.starts_with("openai-chatgpt/")) {
            self.ports.providers.refresh_chatgpt_models(false).await;
        }
        self.apply_loaded_settings(&loaded, &mut s);
        let resume_hits = self.restore_history(loaded);
        s.set_owner_cwd(&self.cwd);
        self.session = Some(s);
        self.attach_lifecycle(false);
        self.log_redaction("resume", &resume_hits);
        self.tools.set_session(&self.session_id(), self.session.as_ref().map(|s| s.path.clone()));
        self.sync_pr_meta();
        // Before the stored mode, which is looked up in the context of the directory it worked in.
        if matches!(how, Reopen::Resume | Reopen::Claim)
            && let Some(dir) = dir.filter(|d| *d != self.cwd)
        {
            if dir.is_dir() {
                self.set_cwd(dir, cwd::Why::Resume).await;
            } else {
                self.notice(format!("the session last worked in {}, which no longer exists", dir.display()));
            }
        }
        if let Some((name, data)) = stored_mode {
            if self.ctx.mode(&name).is_none() {
                self.notice(format!("mode {name} is not defined here; resumed without it"));
            } else {
                // The model and thinking level in force before the mode, so leaving it restores them.
                let prev_model = data["prevModel"].as_str().map(String::from);
                let prev_thinking =
                    data["prevThinking"].as_str().and_then(Thinking::parse).unwrap_or(self.model.thinking);
                let by_model = data["byModel"].as_bool().unwrap_or(false);
                let prev_thinking_source = ThinkingSource::parse(data["prevThinkingSource"].as_str());
                let prev_chain = serde_json::from_value::<ModelChain>(data["prevChain"].clone())
                    .ok()
                    .filter(|c| c.index < c.models.len());
                self.plan.mode =
                    Some(ModeState { name, prev_model, prev_chain, prev_thinking, prev_thinking_source, by_model });
            }
        }
        self.resumed = true;
        self.sync_plugin_session();
        self.session_start_hook().await;
        match how {
            Reopen::Resume => {
                self.replay_history();
                self.notice(format!("resumed {}", path.display()));
            }
            Reopen::Fork => self.notice(format!("── forked: continuing in {}", path.display())),
            Reopen::Claim | Reopen::Rewind => {}
        }
        self.announce_waiting_notify();
        self.emit_status();
        true
    }

    /// Model, thinking level and stored costs of a loaded session; a pinned flag wins over the file.
    fn apply_loaded_settings(&mut self, loaded: &Loaded, s: &mut SessionFile) {
        if self.run.pin_model {
            s.model_change(&self.model.model.id);
            s.custom("model_chain", json!(self.model.chain));
        } else {
            self.model.chain = None;
            if let Some(m) = loaded.model.as_deref() {
                match self.ports.providers.resolve(m) {
                    Ok((spec, _)) => {
                        self.model.model = spec;
                        self.model.chain = loaded.model_chain.as_ref().and_then(|v| {
                            if v["committed_model"].as_str().is_some_and(|id| id != self.model.model.id) {
                                return None;
                            }
                            serde_json::from_value::<ModelChain>(v.clone()).ok().filter(|c| c.index < c.models.len())
                        });
                    }
                    Err(e) => self.error(format!("session model {m}: {e}")),
                }
            }
        }
        self.sync_model_state();
        if let Some(t) = loaded.thinking.as_deref().and_then(Thinking::parse).filter(|_| !self.run.pin_thinking) {
            self.model.thinking = t;
            self.model.thinking_source = ThinkingSource::parse(loaded.thinking_source.as_deref());
            self.model.live_thinking.set(t);
        } else if self.run.pin_thinking {
            s.thinking_change(self.model.thinking.as_str(), self.model.thinking_source.name());
        }
        for u in &loaded.usage {
            self.costs.cost.add_stored(&u.provider, &u.model, &u.usage);
        }
        self.settle_prices();
    }

    /// Messages, ids, plugin context, review base, todo and title of a loaded session. Returns the
    /// secrets redacted on the way in, to be logged once the session file is open.
    fn restore_history(&mut self, loaded: Loaded) -> Vec<secrets::Hit> {
        // Sessions written before redaction, or with it off, may hold secrets.
        let mut msgs = loaded.messages;
        let mut resume_hits = Vec::new();
        for m in msgs.iter_mut() {
            secrets::merge(&mut resume_hits, self.redact_message(m));
        }
        self.messages = History::load(msgs, loaded.entry_ids);
        self.plugin_ctx = loaded.plugin_context;
        for v in self.plugin_ctx.values_mut() {
            let r = secrets::redact(v, &self.cwd);
            *v = r.text;
            secrets::merge(&mut resume_hits, r.hits);
        }
        self.plan.review_base = loaded.review_base.and_then(|v| serde_json::from_value(v).ok());
        // A resumed session keeps the arm it started in; one from before the test stays out of it.
        let off = self.ports.providers.cfg().mu.experiment.tools == mu_base::config::ToolsExperiment::Off;
        let stored = loaded.tool_arm.as_deref().and_then(mu_base::config::ToolArm::parse);
        self.tools.tool_arm.set(self.run.parent_arm.unwrap_or(if off { None } else { stored }));
        self.claude_checkpoint = loaded.claude_runtime.and_then(|v| serde_json::from_value(v).ok());
        self.antigravity_checkpoint = loaded.antigravity_runtime.and_then(|v| serde_json::from_value(v).ok());
        self.codex_checkpoint = loaded.codex_runtime.and_then(|v| serde_json::from_value(v).ok());
        let phases = loaded.todo.and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
        self.tools.set_todo(phases);
        self.emit(AgentEvent::Todo(self.tools.todo_json()));
        self.title.text = loaded.title;
        self.title.requested = self.title.text.is_some();
        self.compaction.state = loaded.compaction;
        self.compaction.fresh_from = if self.compaction.state.is_some() { self.messages.len() } else { 0 };
        self.compaction.since = self.messages.len();
        self.user_turn = self.messages.iter().filter(|m| matches!(m, Message::User { .. })).count() as u32;
        resume_hits
    }

    /// Notes the `mu notify` messages waiting in a resumed session; they go out with the next prompt.
    fn announce_waiting_notify(&mut self) {
        if !self.mail.notify {
            return;
        }
        let waiting = inbox::pending(&self.session_id());
        if waiting.is_empty() {
            return;
        }
        let mut from: Vec<&str> = Vec::new();
        for n in &waiting {
            if !from.contains(&n.from.as_str()) {
                from.push(&n.from);
            }
        }
        self.notice(format!(
            "{} message(s) from mu notify waiting (from {}); they go out with your next prompt",
            waiting.len(),
            from.join(", ")
        ));
        self.mail.announced.extend(waiting.into_iter().map(|n| n.name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::agent;
    use mu_testutil::block_on_local as run;

    #[test]
    fn context_limit_resume_discovers_the_chatgpt_max_before_the_first_prompt() {
        run(async {
            use mu_provider::provider::endpoint::GatewaySource;
            use mu_testutil::{Reply, fake_server};
            let (base, _) = fake_server(vec![Reply::new(
                200,
                r#"{"models":[{
                "slug":"gpt-6.3-astra","visibility":"list","context_window":272000,"max_context_window":1000000
            }]}"#,
            )])
            .await;
            let dir = mu_testutil::tmp();
            let auth = dir.path().join("auth.json");
            let (mut a, _events) = agent(vec![]);
            std::fs::write(
                &auth,
                json!({"version":3, "chatgpt":{
                    "apiBase":base, "authBase":base, "active":"oaiapp_test", "accounts":[{
                        "clientId":"oaiapp_test", "subject":dir.path(), "added":"2026-01-01",
                        "tokens":{"idToken":"fake-id", "accessToken":"fake-access", "refreshToken":"fake-refresh",
                            "refreshAt":i64::MAX / 2, "scopes":[mu_provider::auth::chatgpt::DIRECT_SCOPE]}
                    }]
                }})
                .to_string(),
            )
            .unwrap();
            let id = "openai-chatgpt/gpt-6.3-astra";
            let cfg = Configs::from_models_toml(&format!("[compaction.thresholds]\n'{id}' = 'f250000'"));
            a.ports.providers = Rc::new(Providers::for_tests_with_auth(
                Rc::new(cfg),
                GatewaySource::new(a.ports.plugins.gateway_start()),
                auth,
            ));
            assert!(a.ensure_session().await);
            let session = a.session.as_mut().unwrap();
            session.model_change(id);
            session.context_limit_change(id, true);
            let path = session.path.clone();
            assert!(a.load_session(&path).await);
            assert_eq!(a.thresholds(), (1_000_000, 850_000));
            a.set_context_limit(false).await;
            assert_eq!(a.thresholds(), (272_000, 250_000));
        });
    }

    #[test]
    fn context_limit_follows_only_this_model_and_session() {
        run(async {
            let mut cfg = Configs::from_models_toml(
                "[models.\"claude-code/opus\"]\ncontext_window = 272000\n\
                 [compaction.thresholds]\n\"claude-code/*\" = \"f250000\"",
            );
            cfg.mu.claude.command = Some("/context-limit/claude".into());
            let (mut a, _) = crate::testing::agent_with(vec![], cfg);
            mu_provider::model::claude_models::save_window(&a.ports.providers.cfg().mu.claude, "opus", 1_000_000);
            a.set_model("claude-code/opus");
            assert_eq!(a.thresholds(), (272_000, 250_000));
            a.set_context_limit(true).await;
            assert_eq!(a.snapshot().context_window, 1_000_000);
            assert_eq!(a.thresholds(), (1_000_000, 850_000));
            assert!(a.ensure_session().await);
            let path = a.session.as_ref().unwrap().path.clone();
            a.set_model("claude-code/sonnet");
            assert_eq!(a.thresholds().1, 250_000);
            a.set_model("claude-code/opus");
            assert_eq!(a.thresholds(), (1_000_000, 850_000));
            a.new_conversation(false, "new").await;
            assert_eq!(a.thresholds(), (272_000, 250_000));
            assert!(a.load_session(&path).await);
            assert_eq!(a.thresholds(), (1_000_000, 850_000));
            a.set_context_limit(false).await;
            assert_eq!(a.thresholds(), (272_000, 250_000));
            assert!(a.load_session(&path).await);
            assert_eq!(a.thresholds(), (272_000, 250_000));
        });
    }

    #[test]
    fn pinned_resume_persists_the_selected_chain_even_for_the_same_model() {
        run(async {
            let (mut a, _) = agent(vec![]);
            assert!(a.ensure_session().await);
            let path = a.session.as_ref().unwrap().path.clone();
            let id = a.model.model.id.clone();
            a.model.chain =
                Some(ModelChain { models: vec![id, "example/fallback".into()], index: 0, threshold_ms: 123 });
            a.run.pin_model = true;
            assert!(a.load_session(&path).await);
            let loaded = format::load(&path).unwrap();
            assert_eq!(loaded.model_chain.unwrap()["threshold_ms"], 123);
        });
    }

    #[test]
    fn resume_drops_chain_when_the_stored_model_cannot_resolve() {
        run(async {
            let (mut a, _) = agent(vec![]);
            assert!(a.ensure_session().await);
            let path = a.session.as_ref().unwrap().path.clone();
            let s = a.session.as_mut().unwrap();
            s.model_change("invalid");
            s.custom("model_chain", json!({"models":["invalid", "example/fallback"], "index":0, "threshold_ms":123}));
            assert!(a.load_session(&path).await);
            assert!(a.model.chain.is_none());
        });
    }
}
