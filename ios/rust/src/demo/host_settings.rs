//! What the sample host answers for Settings: one state per area, kept for the workspace so a change made in one
//! visit reads back in the next. A call an area does not know falls through to the demo host's own handlers.

use serde_json::Value;

use super::{
    diagnostics, github, settings_accounts as accounts, settings_agent as agent, settings_dependencies as dependencies,
    settings_mcp as mcp, settings_memory as memory, settings_models as models, settings_permissions as permissions,
    settings_remotes as remotes, settings_web as web,
};

/// An area's answer to one call, with the values the host pushes after the reply.
pub(super) struct Answered {
    pub(super) result: Result<Value, String>,
    pub(super) pushes: Vec<(String, Value)>,
}

impl Answered {
    pub(super) fn ok(value: Value) -> Self {
        Self { result: Ok(value), pushes: Vec::new() }
    }

    pub(super) fn err(message: impl Into<String>) -> Self {
        Self { result: Err(message.into()), pushes: Vec::new() }
    }

    pub(super) fn pushing(mut self, name: &str, data: Value) -> Self {
        self.pushes.push((name.to_owned(), data));
        self
    }
}

#[derive(Default)]
pub(super) struct Settings {
    models: models::Sample,
    accounts: accounts::Sample,
    permissions: permissions::Sample,
    agent: agent::Sample,
    dependencies: dependencies::Sample,
    mcp: mcp::Sample,
    memory: memory::Sample,
    remotes: remotes::Sample,
    github: github::Sample,
    diagnostics: diagnostics::Sample,
    web: web::Sample,
}

impl Settings {
    /// The model state, for the calls and commands the demo host answers itself.
    pub(super) fn models(&mut self) -> &mut models::Sample {
        &mut self.models
    }

    pub(super) fn call(&mut self, name: &str, args: &Value) -> Option<Answered> {
        if name == mu_front::host::web::WEB_STATE {
            self.web.set_stored_keys(self.accounts.stored_key_ids());
        }
        self.models
            .call(name, args)
            .or_else(|| self.accounts.call(name, args))
            .or_else(|| self.permissions.call(name, args))
            .or_else(|| self.agent.call(name, args))
            .or_else(|| self.dependencies.call(name, args))
            .or_else(|| self.mcp.call(name, args))
            .or_else(|| self.memory.call(name, args))
            .or_else(|| self.remotes.call(name, args))
            .or_else(|| self.github.call(name, args))
            .or_else(|| self.diagnostics.call(name, args))
            .or_else(|| self.web.call(name, args))
    }
}
