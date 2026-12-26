# Model roles

A role is a name for a model, set in mu's own `models.toml` (see [below](#models-toml)). Select one with `--model @role`, `/model @role`, or in the `model:` list of a [custom agent](custom-agents.md).

Model and thinking changes apply on the next request. Switching back before then does not discard the live Claude Code, Codex or Antigravity session or change the outgoing prompt cache prefix.

`/roles` (Alt+M in the terminal) edits the saved roles: every role is listed, set or not, with the model it points at and what it is for, and the screen names the active set and the `models.toml` it writes to. Highlighting one shows what uses it, which of your agents list it, and what it is now: its model, or (when unset) the role mu uses instead. `/roles @role` opens that role's editor directly. The same descriptions appear in the `model` option of an [ACP](acp.md) client. `/roles` never changes the current session: `/model` does that.

| Role | Used for | When unset |
|---|---|---|
| `default` | The model a new session starts with unless a model is specified; a choice when you approve a plan | no automatic model selection |
| `plan` | The built-in plan mode's `model: "@plan"` ([Modes](modes.md)) | the session keeps its model |
| `task` | `task` subagents (they can edit and run commands), and agents whose `model:` names nothing you have set | `@default` |
| `scout` | `scout` subagents: read-only research, plan-mode research, the `/review` scouts | `@smol`, then `@default` |
| `review` | `task` subagents the model starts for code review, when the role or a fallback has a model; the `/review` lead (its scouts run on `@scout`) | `@plan`, then `@default` |
| `smol` | Session titles, plugins that ask for a model, a cheap choice when you approve a plan | `@default` |
| `memory` | The memory plugin's background review of sessions | `@smol`, then `@default` |
| `slow` | A stronger model offered when you approve a plan | not offered |

Roles in `cycle_order` are the ones offered when you approve a plan, and when you approve the model's request to enter a mode. Roles that only appear in `models.toml` and that nothing in mu or your agents refers to (omp's `commit`, say) are not listed.

Enter on a role in `/roles` opens its editor: **Model** (a concrete model; the list is fetched only then; unassigned, it names the role the chain reaches), **Thinking** (`No override`, or `off` to `max`), **Clear assignment** (only while a model is assigned; Save then removes the key, so the fallback chain applies again), **Save** and **Cancel**. A custom role also has **Fallbacks** — every other role, each one toggled into the chain in the order you add it, tried in that order before `@task`'s chain when the role has no model, and reflected in the **Model** row as you add them — **Description** (what the model reads when it may delegate the role; its first line is shown beside it), **Delegate** (whether the model may pick the role for a `task` subagent) and **Delete role…**, a confirmation that names the other sets that keep the role and the agents that use it before removing it from this set and dropping its `[roles.<name>]` settings. Nothing is written until Save, and Esc or Cancel discards the draft. Changing only the model keeps the role's existing thinking suffix. Saving writes to the set that was shown when the editor opened, and never switches the current session; running sessions keep their model, and later reads of the role see the new value. Roles your agents or `cycle_order` name but mu has no use for are listed as `custom role`; an agent whose role is unset takes the `task` model.

`@role` that is not configured fails with a message that names what the role is for and its fallback chain.

Signing in makes models available; it does not select one. In [first-session setup](usage.md#your-first-session), choose a model for this session only, or save it as `@default` for new sessions in this profile's active set. Later, use `/model` to switch the current session and `/roles @default` to change the saved default. Non-interactive runs need a model from an explicit selector, a configured agent or the saved default, not an interactive setup choice.

## models.toml

The session model picker in the terminal, desktop app and iOS shares the host profile’s `picker_exclude` list. Use exact `provider/model` IDs, without a thinking level. Hiding a model leaves the current session, assigned `@roles`, explicit model IDs and the role and failover editors unchanged.

mu reads model config from `models.toml` in its profile home (`~/.mu/models.toml`, or `~/.mu/profiles/<name>/models.toml` under a profile), never from omp's files. It holds the roles, the plan-approval `cycle_order`, per-model limits (what `models.yml` did) and compaction thresholds:

```toml
set = "openai"                        # the active set; optional
cycle_order = ["smol", "default", "slow"]
picker_exclude = ["modal/org/model"]

[sets.main]
default = "anthropic/claude-opus-5-5:high"
smol = "anthropic/claude-haiku-5-5"

[sets.openai]
default = "openai/gpt-5.6:high"

[failover]
wait_threshold = "30s"                # global; independent of retry wait

[failover.sets.main]
default = ["openai/gpt-5.6:high", "other/model"] # ordered concrete alternatives

[failover.sets.openai]
default = ["anthropic/claude-opus-5-5:high"] # independent chain for this set

[roles.writer]                        # settings only a custom role has
description = "Long-form docs"        # what the model reads when it may delegate the role
fallback = ["smol"]                   # roles tried, in order, when @writer has no model
delegate = true                       # the model may pick @writer for a task subagent

[models."modal/a/b"]                  # the full provider/model id
context_window = 1048576
max_tokens = 65536

[compaction.thresholds]               # an integer caps the window, "N%" is a share of it, "fN" a fixed token count; keys may be globs
"openai/*" = "50%"
```

Every role lives in a **set**: a complete role list, usually one per provider. With one set (`main` by default) you never see sets. A role a set leaves out falls back along the chain in the table above, within that set. The active set is `set` if it names one; otherwise the only set, else `main`, else the first by name (and the file warns at startup when `set` is missing or wrong with several sets). `[roles.<name>]` is not part of a set: a custom role's `description`, `fallback` and `delegate` belong to the role in every set, while the model it points at is per set.

`/modelset` switches sets: bare it lists them, `/modelset <name>` makes one active for this profile (new sessions and subagents follow, and the current session moves to the set's `@default`, or the active mode's model). `/modelset new <name>` copies the active set and switches to it, `delete`, `rename`, and `import` complete it. `/roles` edits roles in the active set.

### Rate-limit failover

Failover is opt-in: configure an ordered list of concrete `provider/model` selectors, optionally with a thinking suffix, for a role in each set where you want it. In `/roles`, open the role, choose **Rate-limit failover…**, then **Add model…**; select an existing entry to move or remove it. **Done** returns to the role draft, and the role's **Save** persists its assignment and chain together; **Cancel** discards the draft. **Failover settings…** on the role list saves the global wait threshold separately. The example above shows the equivalent `models.toml` settings. Invalid selectors in the file are ignored with a warning; role selectors such as `@smol` are not alternatives.

This chain is distinct from the fallback between *roles* when a role is unset. If `@task` resolves to an assigned `@default`, for example, mu uses `default`'s failover chain in the active set, not `task`'s. Selecting a concrete model directly instead of a role does not attach a chain. An absent or empty chain leaves ordinary provider retry behavior unchanged; there is no automatic choice of another model.

The threshold defaults to `30s` and applies across sets and roles. For a classified rate limit, a missing advertised delay or one greater than the threshold advances immediately; a delay at or below it is retried subject to the normal [`[retry]` policy](config.md) and attempt limit. Exhausting attempts advances to the next candidate. The retry policy's own wait limit still applies: if it rejects a delay within the failover threshold, mu advances instead of waiting. A provider instruction not to retry the rate-limited request also advances immediately.

Rate limits include HTTP 429 and recognized in-stream errors, such as Anthropic `rate_limit_error` and OpenAI Responses `rate_limit_exceeded`. Anthropic's HTTP 400 for a spent credit balance advances immediately, or ends the turn if there is no chain. Authentication errors, context overflow, server overload and cancellation do not trigger failover.

When the primary is `claude-code/*`, a CLI error reporting a five-hour or weekly limit, `rate_limit_error` or `API Error: 429` advances immediately. Antigravity reports an exhausted quota as ordinary reply text with no error code: a reply consisting only of `⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in <duration>.` (a duration such as `4h54m1s`) advances immediately too, and the warning is not added to history. Any other wording, or other text around it, is an ordinary reply. In both cases the next provider receives the task and completed mu tool calls and results, not the CLI's private runtime state. Failover targets must use the streaming provider API; `claude-code/*`, Codex CLI and Antigravity runtime models are skipped.

Before trying a candidate, mu skips models it cannot resolve, models without image support when the history contains images, and models whose estimated history plus system and tool overhead reaches their context window. It reports skips. If no candidate remains, the rate-limit error is returned; the committed model stays unchanged. Compatibility checks do not guarantee that a provider will accept the request.

The TUI leaves any partial response visible as incomplete, announces the candidate, and marks it as trying failover in the status line. The request starts again on that candidate without adding the abandoned partial response to history or executing its tools. Only a successful candidate response changes the session's model; later requests continue from that position in the chain, not back at the primary. A candidate's explicit thinking suffix applies on success. Manually switching to a role constructs a fresh chain; switching directly to a model clears it.

The chain, threshold and progress are saved in the session and restored on resume (or fork/rewind on the active branch), rather than silently adopting later configuration edits. A pinned model on resume takes precedence. To use changed settings in an existing session, switch to the role again. `/modelset new` copies the active set's failover settings; rename moves them and delete removes them. Switching sets selects the new set's session model and policy as described above; editing a saved role alone does not switch the current session.

A relay stream drop (such as `upstream_stream_truncated` or `upstream_http2_stream_error`) advances immediately if nothing streamed. If it showed only reasoning, mu can retry that model once before advancing. With no further model, the normal retry budget applies. If reply text or a tool call was already shown, the turn fails without retrying or advancing.

Role-selected subagents also use their role's chain. A direct model selection has no role chain. This is not a general failover policy for one-shot internal requests such as title generation, compaction or plugin model calls.

### Refusals after reasoning only

When Anthropic's Messages API stops with a `reasoning_extraction` refusal after streaming only reasoning, mu tries the same request once more. If it gets the same refusal, mu advances through compatible models in the role's failover chain. A model that answers becomes the session's model. If the chain is exhausted, the model that refused twice gets one more request at its lowest effort, if that effort is lower. The override applies only to that request. Other refusals, including those after reply text or a tool call, are not retried. Refused replies do not enter the conversation. To save them for diagnosis, see [`dump_refusals`](config.md).

## Import settings from another tool

First-session setup can offer to copy supported settings from omp, pi, Claude Code or Codex on the agent's host. Read the preview before confirming, or skip it and choose a model yourself. Imports write to the selected mu profile without changing the source files. They don't copy OAuth or CLI logins; pi can copy [supported API keys and endpoint credentials](providers.md#importing-pis-endpoints-and-keys). [MCP imports](mcp.md) are separate.

From the shell on the host, pick `--from omp`, `--from pi`, `--from claude-code` or `--from codex`. For example:

```sh
mu models import --from codex --dry-run  # preview without writing
mu models import --from codex            # preview, then ask before writing
```

`--yes` skips confirmation. Without `--from`, the CLI looks only for omp or pi and asks if both have something to copy; scripts should name the source. `/modelset import [omp|pi]` is the interactive omp/pi command outside setup.

### Importing omp's config

mu copies `modelRoles` as set `main`, each `modelPresets.<name>.modelRoles` as set `<name>`, `cycleOrder`, the limits in omp's `models.yml`, `compaction.modelThresholds`, and thresholds from `[compaction.model_thresholds]` in mu's old `config.toml`. If `models.toml` exists, only an explicit CLI `--force` replaces it.

### Importing pi's setup

`mu models import --from pi` reads pi's agent directory (`~/.pi/agent` or `$PI_CODING_AGENT_DIR`). The preview shows what can be copied and why some items are skipped; it and the import report don't show key values. Each part goes in on its own:

| pi | mu |
|---|---|
| `settings.json` `defaultProvider` + `defaultModel` | role `default` of set `main` (`provider/model`; pi and mu name providers alike). Skipped when one is missing or the provider is a `models.json` provider mu did not import |
| `defaultThinkingLevel` | the role's `:level` suffix (`minimal` is `low`) |
| `compaction.modelOverrides.<provider/model>.reserveTokens` | `[compaction.thresholds]` `"provider/model" = "f<window - reserve>"`, only for a `models.json` model, whose context window is known; `keepRecentTokens` has no equivalent. Other models are skipped: set the threshold by hand |
| `models.json` providers with `api: "openai-completions"` | custom endpoints, see [providers.md](providers.md#importing-pis-endpoints-and-keys) |
| `auth.json` `api_key` entries | keys, see [providers.md](providers.md#importing-pis-endpoints-and-keys) |
| `theme` | `[theme] source`: `dark` is `tokyo-night`, `light` is `catppuccin-latte`, `system` is `terminal`; a custom pi theme is skipped |
| `hideThinkingBlock` | `[display] hide_thinking_block` ([config.md](config.md)) |
| `enabledModels` | not imported |

An existing `models.toml`, a key mu already stores, a `[theme] source` or `[display] hide_thinking_block` in `config.toml` are kept and reported as skipped; `--force` replaces them (`--force` replaces the whole `models.toml`, as for omp). A custom endpoint is never replaced. The other parts still import when `models.toml` exists.

### Importing Claude Code or Codex settings

| Source | Reads | Writes |
|---|---|---|
| `claude-code` | `model` and `effortLevel` in `settings.json` under `[claude] config_dir`, `$CLAUDE_CONFIG_DIR` or `~/.claude`, in that order | `claude-code/<model>[:level]` as the `main` set's default |
| `codex` | Top-level `model` and `model_reasoning_effort` in `config.toml` under `$CODEX_HOME` or `~/.codex` | `codex/<model>[:level]` as the `main` set's default |

Only a compatible model and effort are copied. Other runtime settings and logins aren't copied, and an existing `models.toml` is never overwritten by these two imports (`--force` is only for omp and pi). The selected runtime still needs to be installed and signed in on the host; see [Providers](providers.md#connect-a-provider).
