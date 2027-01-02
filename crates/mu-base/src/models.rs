use crate::config::Configs;
use anyhow::{Result, anyhow, bail};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Thinking {
    Off,
    Low,
    Medium,
    High,
    XHigh,
    Max,
    /// Codex's long-running mode, not a deeper effort: only models that advertise `persistent` take it.
    Persistent,
}

impl Thinking {
    pub const NAMES: [&'static str; 7] = ["off", "low", "medium", "high", "xhigh", "max", "persistent"];

    /// The level names to offer for a model that does or does not take `persistent`.
    pub fn levels(persistent: bool) -> &'static [&'static str] {
        &Self::NAMES[..Self::NAMES.len() - usize::from(!persistent)]
    }

    /// The level in effect on a model that does or does not take `persistent`.
    pub fn effective(self, persistent: bool) -> Self {
        if self == Self::Persistent && !persistent { Self::Max } else { self }
    }

    pub fn as_str(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "off" => Self::Off,
            "low" | "minimal" => Self::Low,
            "medium" => Self::Medium,
            "high" => Self::High,
            "xhigh" => Self::XHigh,
            "max" => Self::Max,
            "persistent" => Self::Persistent,
            _ => return None,
        })
    }

    /// The next level; `persistent` says whether the model takes it.
    pub fn cycle(self, persistent: bool) -> Self {
        match self {
            Self::Off => Self::Low,
            Self::Low => Self::Medium,
            Self::Medium => Self::High,
            Self::High => Self::XHigh,
            Self::XHigh => Self::Max,
            Self::Max if persistent => Self::Persistent,
            Self::Max | Self::Persistent => Self::Off,
        }
    }

    pub fn budget(self) -> Option<u32> {
        match self {
            Self::Off => None,
            Self::Low => Some(4096),
            Self::Medium => Some(8192),
            Self::High => Some(16384),
            Self::XHigh => Some(32768),
            Self::Max => Some(64000),
            Self::Persistent => None,
        }
    }
}

/// Wire protocol of a request. The strings are omp's (`Message::Assistant.api`), so sessions stay
/// readable by omp in both directions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Api {
    #[serde(rename = "anthropic-messages")]
    AnthropicMessages,
    #[serde(rename = "openai-responses")]
    OpenAiResponses,
    #[serde(rename = "openai-completions")]
    OpenAiCompletions,
}

impl Api {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AnthropicMessages => "anthropic-messages",
            Self::OpenAiResponses => "openai-responses",
            Self::OpenAiCompletions => "openai-completions",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "anthropic-messages" => Self::AnthropicMessages,
            "openai-responses" => Self::OpenAiResponses,
            "openai-completions" => Self::OpenAiCompletions,
            _ => return None,
        })
    }
}

/// How a model takes its reasoning level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThinkingMode {
    /// Gateway-routed: mu sends a budget and `output_config.effort`, the gateway adapts them.
    #[default]
    Gateway,
    /// Not a reasoning model: no thinking parameters.
    None,
    /// Anthropic `thinking: {type: enabled, budget_tokens}`.
    Budget,
    /// Anthropic budget plus `output_config.effort`.
    BudgetEffort,
    /// Anthropic `thinking: {type: adaptive}` plus `output_config.effort`.
    AnthropicAdaptive,
    /// OpenAI-style `reasoning.effort` / `reasoning_effort`.
    Effort,
    /// A server toggled by request parameters (vLLM chat-template switches): the model's
    /// `extra_body_on`/`extra_body_off` maps, with no effort value.
    Template,
}

impl ThinkingMode {
    /// Parses omp's catalog `thinking.mode`; an unknown mode is treated as no reasoning.
    pub fn parse(s: &str) -> Self {
        match s {
            "budget" => Self::Budget,
            "anthropic-budget-effort" => Self::BudgetEffort,
            "anthropic-adaptive" => Self::AnthropicAdaptive,
            "effort" => Self::Effort,
            "template" => Self::Template,
            _ => Self::None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ThinkingSpec {
    pub mode: ThinkingMode,
    /// The efforts the model accepts, lowest first, as omp names them (`minimal`..`max`).
    pub efforts: Vec<String>,
}

fn effort_rank(name: &str) -> Option<i32> {
    Some(match name {
        "minimal" => 0,
        "low" => 1,
        "medium" => 2,
        "high" => 3,
        "xhigh" => 4,
        "max" => 5,
        _ => return None,
    })
}

/// The effort in `efforts` nearest to mu's `level` (ties go to the lower one). `None` for
/// `Off`, or when the ladder is empty. `Persistent` is itself when listed, else the highest effort.
pub fn clamp_effort(level: Thinking, efforts: &[String]) -> Option<&str> {
    if level == Thinking::Off {
        return None;
    }
    if level == Thinking::Persistent {
        let listed = efforts.iter().find(|e| *e == "persistent").map(String::as_str);
        return listed.or_else(|| clamp_effort(Thinking::Max, efforts));
    }
    let want = level as i32;
    efforts
        .iter()
        .filter_map(|e| Some((e.as_str(), effort_rank(e)?)))
        .min_by_key(|(_, r)| ((r - want).abs(), *r))
        .map(|(e, _)| e)
}

/// The lowest effort the model offers, when that asks for less reasoning than `level`.
pub fn lower_effort(spec: &ThinkingSpec, level: Thinking) -> Option<Thinking> {
    if level == Thinking::Off || spec.mode == ThinkingMode::None {
        return None;
    }
    let floor =
        spec.efforts.iter().filter_map(|e| Thinking::parse(e)).min_by_key(|t| *t as usize).unwrap_or(Thinking::Low);
    let distinct = spec.efforts.is_empty() || clamp_effort(level, &spec.efforts) != clamp_effort(floor, &spec.efforts);
    ((floor as usize) < level as usize && distinct).then_some(floor)
}

/// Per-model flags for Chat Completions servers, as omp resolves them in its catalog.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CompletionsCompat {
    pub max_tokens_field: String,
    pub supports_developer_role: bool,
    pub supports_multiple_system_messages: bool,
    pub supports_usage_in_streaming: bool,
    pub reasoning_content_field: Option<String>,
    /// Replay captured reasoning without requiring a placeholder when it is absent.
    pub replay_reasoning_content: bool,
    pub requires_reasoning_content_for_tool_calls: bool,
    pub requires_reasoning_content_for_all_assistant_turns: bool,
    pub requires_assistant_content_for_tool_calls: bool,
    /// Whether reasoning replayed on tool turns may be a synthetic `"."` when none was captured.
    pub allows_synthetic_reasoning_content_for_tool_calls: bool,
    /// The value sent for missing reasoning where synthetic placeholders are refused.
    pub synthetic_reasoning_content_fallback: Option<String>,
    /// `omit`, `lowest-effort` or `none-effort`.
    pub reasoning_disable_mode: Option<String>,
    pub thinking_format: Option<String>,
    pub strip_image_input: bool,
    /// Extra request fields merged into every request (custom endpoints only).
    pub extra_body: serde_json::Map<String, serde_json::Value>,
    /// Merged after `extra_body` while thinking is on / off.
    pub extra_body_on: serde_json::Map<String, serde_json::Value>,
    pub extra_body_off: serde_json::Map<String, serde_json::Value>,
}

impl Default for CompletionsCompat {
    fn default() -> Self {
        Self {
            max_tokens_field: "max_tokens".into(),
            supports_developer_role: false,
            supports_multiple_system_messages: true,
            supports_usage_in_streaming: true,
            reasoning_content_field: None,
            replay_reasoning_content: false,
            requires_reasoning_content_for_tool_calls: false,
            requires_reasoning_content_for_all_assistant_turns: false,
            requires_assistant_content_for_tool_calls: false,
            allows_synthetic_reasoning_content_for_tool_calls: true,
            synthetic_reasoning_content_fallback: None,
            reasoning_disable_mode: None,
            thinking_format: None,
            strip_image_input: false,
            extra_body: Default::default(),
            extra_body_on: Default::default(),
            extra_body_off: Default::default(),
        }
    }
}

/// Per-model flags for the native Anthropic wire, from omp's catalog.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AnthropicQuirks {
    /// `thinking.supportsDisplay`: adaptive thinking may ask for `display: "summarized"`.
    /// `None` means unknown, which budget thinking treats as supported.
    // Travels with a relayed spec; the catalog's own value is set after `anthropicCompat` is read (`Row::spec`).
    pub supports_display: Option<bool>,
    /// The model's lowest thinking setting is `between_tools`; it rejects `disabled`.
    pub supports_between_tools_thinking: bool,
    pub between_tools_effort: Option<String>,
    /// What "thinking off" sends: `between-tools`, `omit`, `adaptive`, anything else is `disabled`.
    pub disabled_thinking: Option<String>,
    pub requires_thinking_enabled: bool,
    pub disable_adaptive_thinking: bool,
    /// `None` means supported.
    pub supports_context_management: Option<bool>,
}

/// Provider prefix reserved for the Claude Code CLI runtime (`claude-code/<alias-or-id>`).
pub const CLAUDE_CODE_PROVIDER: &str = "claude-code";

/// Provider prefix reserved for the Antigravity ACP runtime (`antigravity/<model>`).
pub const ANTIGRAVITY_PROVIDER: &str = "antigravity";

/// Provider prefix reserved for the Codex CLI app-server runtime (`codex/<model>`).
pub const CODEX_PROVIDER: &str = "codex";

/// Which execution runtime drives a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeKind {
    /// mu's built-in HTTP provider loop (direct API, custom endpoint, or gateway).
    #[default]
    Provider,
    /// Local Claude Code CLI subprocess (`claude -p` stream-json + in-process SDK MCP).
    ClaudeCode,
    /// Local Antigravity CLI ACP subprocess (`antigravity acp` + in-process loopback HTTP MCP).
    Antigravity,
    /// Local Codex CLI app-server subprocess (`codex app-server --listen stdio://` + loopback HTTP MCP).
    Codex,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ModelSpec {
    /// `provider/model`
    pub id: String,
    pub provider: String,
    pub context_window: u32,
    pub max_output: u32,
    pub api: Api,
    /// Routed to the provider's own API with the user's key rather than through the gateway.
    pub native: bool,
    /// Which runtime executes this model (`Provider` by default for older wire/session records).
    #[serde(default)]
    pub runtime: RuntimeKind,
    /// The id without the `provider/` prefix, which a native request sends; the gateway takes `id`.
    pub wire_id: String,
    pub thinking: ThinkingSpec,
    pub images: bool,
    pub compat: Option<CompletionsCompat>,
    pub anthropic: AnthropicQuirks,
}

impl ModelSpec {
    pub fn set_context_window(&mut self, window: u32) {
        self.context_window = window;
        self.max_output = self.max_output.min(window);
    }

    pub fn takes_persistent(&self) -> bool {
        self.thinking.efforts.iter().any(|e| e == "persistent")
    }

    /// Stands in while no model is chosen (the TUI before `/model`). No request goes out with it.
    pub fn unselected() -> Self {
        Self::gateway("", DEFAULT_WINDOW, DEFAULT_MAX_OUT)
    }

    pub fn is_unselected(&self) -> bool {
        self.id.is_empty()
    }

    pub fn is_claude_code(&self) -> bool {
        self.runtime == RuntimeKind::ClaudeCode
    }

    pub fn is_antigravity(&self) -> bool {
        self.runtime == RuntimeKind::Antigravity
    }

    pub fn is_codex(&self) -> bool {
        self.runtime == RuntimeKind::Codex
    }

    pub fn is_external_runtime(&self) -> bool {
        self.runtime != RuntimeKind::Provider
    }

    /// A model driven by the local Claude Code CLI (`claude-code/<alias-or-id>`).
    pub fn claude_code(wire_id: &str) -> Self {
        Self {
            id: format!("{CLAUDE_CODE_PROVIDER}/{wire_id}"),
            provider: CLAUDE_CODE_PROVIDER.into(),
            context_window: DEFAULT_WINDOW,
            max_output: DEFAULT_MAX_OUT,
            api: Api::AnthropicMessages,
            native: false,
            runtime: RuntimeKind::ClaudeCode,
            wire_id: wire_id.into(),
            thinking: ThinkingSpec::default(),
            images: true,
            compat: None,
            anthropic: AnthropicQuirks::default(),
        }
    }

    /// A model driven by the local Antigravity CLI over ACP (`antigravity/<model>`).
    pub fn antigravity(wire_id: &str) -> Self {
        Self {
            id: format!("{ANTIGRAVITY_PROVIDER}/{wire_id}"),
            provider: ANTIGRAVITY_PROVIDER.into(),
            context_window: DEFAULT_WINDOW,
            max_output: DEFAULT_MAX_OUT,
            api: Api::AnthropicMessages,
            native: false,
            runtime: RuntimeKind::Antigravity,
            wire_id: wire_id.into(),
            thinking: ThinkingSpec {
                mode: ThinkingMode::Effort,
                efforts: vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()],
            },
            images: true,
            compat: None,
            anthropic: AnthropicQuirks::default(),
        }
    }

    /// A model driven by the local Codex CLI over `app-server` (`codex/<model>`).
    pub fn codex(wire_id: &str) -> Self {
        Self {
            id: format!("{CODEX_PROVIDER}/{wire_id}"),
            provider: CODEX_PROVIDER.into(),
            context_window: 272_000,
            max_output: DEFAULT_MAX_OUT,
            api: Api::OpenAiResponses,
            native: false,
            runtime: RuntimeKind::Codex,
            wire_id: wire_id.into(),
            thinking: ThinkingSpec {
                mode: ThinkingMode::Effort,
                efforts: vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()],
            },
            images: true,
            compat: None,
            anthropic: AnthropicQuirks::default(),
        }
    }

    /// A gateway-routed Anthropic Messages model.
    pub fn gateway(id: &str, context_window: u32, max_output: u32) -> Self {
        let (provider, wire_id) = id.split_once('/').unwrap_or(("", id));
        Self {
            id: id.into(),
            provider: provider.into(),
            context_window,
            max_output,
            api: Api::AnthropicMessages,
            native: false,
            runtime: RuntimeKind::Provider,
            wire_id: wire_id.into(),
            thinking: ThinkingSpec::default(),
            images: true,
            compat: None,
            anthropic: AnthropicQuirks::default(),
        }
    }
}

/// Thinking blocks are only replayable to the same api + provider that produced them.
pub fn same_origin(api: &str, provider: &str, model: &ModelSpec) -> bool {
    api == model.api.as_str() && provider == model.provider
}

#[derive(Debug, Clone)]
pub struct GatewayModel {
    pub id: String,
    pub context_length: Option<u32>,
    pub max_output_tokens: Option<u32>,
    /// Gateway-advertised effort ladder for Codex models that take `persistent` on Responses.
    pub codex_efforts: Vec<String>,
}

impl GatewayModel {
    /// Gateway Codex routes that advertise `persistent` need the Responses transport.
    pub fn apply_codex_efforts(&self, spec: &mut ModelSpec) {
        if self.codex_efforts.iter().any(|e| e == "persistent") {
            spec.api = Api::OpenAiResponses;
            spec.wire_id.clone_from(&self.id);
            spec.thinking = ThinkingSpec { mode: ThinkingMode::Effort, efforts: self.codex_efforts.clone() };
        } else if spec.api == Api::OpenAiResponses {
            spec.api = Api::AnthropicMessages;
            spec.thinking = ThinkingSpec::default();
        }
    }
}

pub const DEFAULT_WINDOW: u32 = 200_000;
pub const DEFAULT_MAX_OUT: u32 = 32_000;

/// Splits a trailing `:level`. `auto`/`inherit` mean "no level".
pub fn split_level(v: &str) -> (String, Option<Thinking>) {
    if let Some((m, l)) = v.rsplit_once(':') {
        return match l {
            "auto" | "inherit" => (m.into(), None),
            _ => match Thinking::parse(l) {
                Some(t) => (m.into(), Some(t)),
                None => (v.into(), None),
            },
        };
    }
    (v.into(), None)
}

/// Roles tried in order for an internal call.
pub fn role_chain(role: &str) -> Vec<String> {
    let rest: &[&str] = match role {
        "memory" | "scout" => &["smol", "default"],
        "smol" | "task" | "plan" => &["default"],
        "review" => &["plan", "default"],
        _ => &[],
    };
    std::iter::once(role).chain(rest.iter().copied()).map(String::from).collect()
}

/// `role_chain`, plus a custom role's `[roles.<name>] fallback` list.
pub fn role_chain_for(role: &str, cfg: &Configs) -> Vec<String> {
    if crate::roles::is_builtin(role) {
        return role_chain(role);
    }
    let mut chain = vec![role.to_string()];
    for r in cfg.role_meta(role).unwrap_or_default().fallback {
        if !chain.contains(&r) {
            chain.push(r);
        }
    }
    chain
}

/// Role assignment chain for a task, including the implicit task fallback for custom roles.
pub fn task_role_chain(role: &str, cfg: &Configs) -> Vec<String> {
    if crate::roles::is_builtin(role) {
        role_chain(role)
    } else {
        crate::roles::custom_chain(role, &cfg.role_meta(role).unwrap_or_default().fallback)
    }
}

/// First configured role in the chain, as a selector string (`@role`).
pub fn role_selector(role: &str, cfg: &Configs) -> Option<String> {
    role_chain_for(role, cfg).into_iter().find(|r| cfg.role(r).is_some()).map(|r| format!("@{r}"))
}

/// `native_spec(provider, model)` is the spec of a natively routed model (the user has a key for
/// its provider), or `None` when the gateway serves it.
pub fn resolve(
    sel: &str,
    cfg: &Configs,
    gateway_models: Option<&[GatewayModel]>,
    native_spec: &dyn Fn(&str, &str) -> Option<ModelSpec>,
) -> Result<(ModelSpec, Option<Thinking>)> {
    let (base, mut level) = split_level(sel);
    let base = match base.strip_prefix('@') {
        Some(role) => {
            let v = cfg.role(role).ok_or_else(|| anyhow!(crate::roles::not_configured(role, cfg)))?;
            let (m, l) = split_level(&v);
            level = level.or(l);
            m
        }
        None => base,
    };
    let Some((provider, model)) = base.split_once('/') else {
        bail!("model must be provider/model or @role, got `{base}`");
    };
    let lim = cfg.model_limits(&base);
    if provider == CLAUDE_CODE_PROVIDER {
        if model.is_empty() {
            bail!("claude-code model selector cannot be empty");
        }
        let mut spec = native_spec(provider, model).unwrap_or_else(|| ModelSpec::claude_code(model));
        spec.context_window = lim.and_then(|l| l.context_window).unwrap_or(spec.context_window);
        spec.max_output = lim.and_then(|l| l.max_tokens).unwrap_or(spec.max_output);
        return Ok((spec, level));
    }
    if provider == ANTIGRAVITY_PROVIDER {
        if model.is_empty() {
            bail!("antigravity model selector cannot be empty");
        }
        let mut spec = native_spec(provider, model).unwrap_or_else(|| ModelSpec::antigravity(model));
        spec.context_window = lim.and_then(|l| l.context_window).unwrap_or(spec.context_window);
        spec.max_output = lim.and_then(|l| l.max_tokens).unwrap_or(spec.max_output);
        return Ok((spec, level));
    }
    if provider == CODEX_PROVIDER {
        if model.is_empty() {
            bail!("codex model selector cannot be empty");
        }
        let mut spec = native_spec(provider, model).unwrap_or_else(|| ModelSpec::codex(model));
        spec.context_window = lim.and_then(|l| l.context_window).unwrap_or(spec.context_window);
        spec.max_output = lim.and_then(|l| l.max_tokens).unwrap_or(spec.max_output);
        return Ok((spec, level));
    }
    let gw = gateway_models.and_then(|g| g.iter().find(|m| m.id == base));
    let mut spec = match native_spec(provider, model) {
        Some(s) => s,
        None => {
            let mut s = ModelSpec::gateway(&base, DEFAULT_WINDOW, DEFAULT_MAX_OUT);
            if let Some(g) = gw {
                g.apply_codex_efforts(&mut s);
            }
            s
        }
    };
    // Explicit models.toml limits win, then what the catalog or gateway reports.
    let known = spec.native.then_some((spec.context_window, spec.max_output));
    spec.context_window = lim
        .and_then(|l| l.context_window)
        .or(known.map(|k| k.0))
        .or(gw.and_then(|g| g.context_length))
        .unwrap_or(DEFAULT_WINDOW);
    spec.max_output = lim
        .and_then(|l| l.max_tokens)
        .or(known.map(|k| k.1))
        .or(gw.and_then(|g| g.max_output_tokens))
        .unwrap_or(DEFAULT_MAX_OUT);
    Ok((spec, level))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::*;

    fn cfg() -> Configs {
        Configs::from_models_toml(
            "[sets.main]\ndefault = \"anthropic/claude-sonnet-5-5:medium\"\nsmol = \"modal/a/b:high\"\n\
             [models.\"modal/a/b\"]\ncontext_window = 1000\n[models.\"openai-codex/g\"]\ncontext_window = 272000\n",
        )
    }

    #[test]
    fn level_split() {
        assert_eq!(split_level("a/b:xhigh"), ("a/b".into(), Some(Thinking::XHigh)));
        assert_eq!(split_level("a/b:max"), ("a/b".into(), Some(Thinking::Max)));
        assert_eq!(split_level("a/b:minimal"), ("a/b".into(), Some(Thinking::Low)));
        assert_eq!(split_level("a/b:auto"), ("a/b".into(), None));
        assert_eq!(split_level("a/b:c"), ("a/b:c".into(), None));
    }

    #[test]
    fn levels_parse_cycle_and_budget() {
        for t in Thinking::NAMES.map(|n| Thinking::parse(n).unwrap()) {
            assert_eq!(Thinking::parse(t.as_str()), Some(t));
        }
        assert_eq!(Thinking::parse("ultra"), None);
        let mut t = Thinking::Off;
        let order: Vec<&str> = (0..7)
            .map(|_| {
                t = t.cycle(false);
                t.as_str()
            })
            .collect();
        assert_eq!(order, ["low", "medium", "high", "xhigh", "max", "off", "low"]);
        assert_eq!((Thinking::XHigh.budget(), Thinking::Max.budget()), (Some(32768), Some(64000)));
        assert_eq!(Thinking::Persistent.budget(), None);
        assert_eq!(Thinking::Max.cycle(true), Thinking::Persistent);
        assert_eq!(Thinking::Persistent.cycle(true), Thinking::Off);
        assert_eq!(Thinking::levels(true).last(), Some(&"persistent"));
        assert_eq!(Thinking::levels(false).last(), Some(&"max"));
        assert_eq!(split_level("codex/a:persistent"), ("codex/a".into(), Some(Thinking::Persistent)));
    }

    fn no_native(_: &str, _: &str) -> Option<ModelSpec> {
        None
    }

    #[test]
    fn metadata_precedence() {
        let c = cfg();
        let (m, l) = resolve("@smol", &c, None, &no_native).unwrap();
        assert_eq!(
            (l, m.id.as_str(), m.context_window, m.max_output),
            (Some(Thinking::High), "modal/a/b", 1000, 32000)
        );
        assert_eq!((m.api, m.native, m.wire_id.as_str()), (Api::AnthropicMessages, false, "a/b"));
        let gw = [GatewayModel {
            id: "anthropic/claude-sonnet-5-5".into(),
            context_length: Some(500),
            max_output_tokens: Some(9),
            codex_efforts: Vec::new(),
        }];
        let (m, l) = resolve("@default:low", &c, Some(&gw), &no_native).unwrap();
        assert_eq!((m.context_window, m.max_output, l), (500, 9, Some(Thinking::Low)));
        let (m, _) = resolve("openai-codex/g", &c, Some(&gw), &no_native).unwrap();
        assert_eq!(m.context_window, 272000);
        assert!(resolve("@nope", &c, None, &no_native).is_err());
    }

    #[test]
    fn efforts_clamp_to_the_ladder() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let ladder = l(&["low", "high", "max"]);
        assert_eq!(clamp_effort(Thinking::Off, &ladder), None);
        assert_eq!(clamp_effort(Thinking::Low, &ladder), Some("low"));
        assert_eq!(clamp_effort(Thinking::Medium, &ladder), Some("low")); // a tie goes down
        assert_eq!(clamp_effort(Thinking::XHigh, &ladder), Some("high"));
        assert_eq!(clamp_effort(Thinking::Max, &ladder), Some("max"));
        assert_eq!(clamp_effort(Thinking::Low, &l(&["minimal", "low"])), Some("low"));
        assert_eq!(clamp_effort(Thinking::Low, &[]), None);
        let long = l(&["low", "max", "persistent"]);
        assert_eq!(clamp_effort(Thinking::Persistent, &long), Some("persistent"));
        assert_eq!(clamp_effort(Thinking::Max, &long), Some("max"));
        assert_eq!(clamp_effort(Thinking::Persistent, &ladder), Some("max"));
        assert_eq!(clamp_effort(Thinking::Persistent, &l(&["low", "high"])), Some("high"));
    }

    #[test]
    fn chains() {
        assert_eq!(role_chain("memory"), ["memory", "smol", "default"]);
        assert_eq!(role_chain("scout"), ["scout", "smol", "default"]);
        assert_eq!(role_selector("task", &cfg()).as_deref(), Some("@default"));
    }

    #[test]
    fn a_custom_roles_fallback_extends_its_chain() {
        let c = Configs::from_models_toml("[sets.main]\nsmol = \"a/b\"\n[roles.w]\nfallback = [\"@smol\", \"w\"]\n");
        assert_eq!(role_chain_for("w", &c), ["w", "smol"]);
        assert_eq!(role_chain_for("scout", &c), role_chain("scout"));
        assert_eq!(role_selector("w", &c).as_deref(), Some("@smol"));
        assert_eq!(role_selector("task", &c), None);
        assert_eq!(role_chain_for("ghost", &Configs::default()), ["ghost"]);
    }
}
