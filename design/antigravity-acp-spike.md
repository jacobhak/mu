# Antigravity over ACP as mu's runtime: spike findings

Question: can `mu` drive an unmodified `antigravity acp` (`1.5.20`, using the user's Google login) without triggering the 4x custom-agent quota multiplier, while attaching `mu`'s tools over MCP and keeping `mu`'s permission gate, streaming UI, thinking levels, and session continuity?

- **Binary:** `/home/jacob/.t3/tools/antigravity-acp/linux-x64/versions/18f3e9fde2aa605762b1b0950915fa6675ec19c2fbc207119ef20b1e8ff02ff6/antigravity` (`Antigravity ACP Server 1.5.20`).
- **Invocation:** `antigravity acp --gemini-dir .gemini --app-data-dir antigravity-acp --include-default-customizations=false --disable-telemetry` (with isolated `HOME` containing only `antigravity-oauth-token` and `installation_id`).
- **Note on flags:** `--app-data-dir` must be a **relative** directory name (absolute paths fail with `must not be absolute`).

Result: **`_meta.antigravity.systemPrompt.append` bills at 1.0x quota (NOT 4x), in-process loopback HTTP MCP works natively with eager tool discovery, `session/cancel` and cross-process `session/resume` work cleanly. Main caveat: Antigravity keeps its built-in tools in the schema and auto-executes built-in `read_file` without `session/request_permission`.**

---

## E1: Quota multiplier (`_meta.antigravity.systemPrompt.append` vs default)

Setup: isolated `gemini-4-neon-low` runs, 3 calls per arm (~50–56k uncached input tokens per call), measuring `gemini-5h` and `gemini-weekly` `remaining_fraction` via the documented `statusLine` hook (median of 3 settled reads before/between/after while the host conversation was idle).

| Arm | Uncached input | Cached read | Output | `gemini-5h` delta | `5h` / 100k uncached in | Ratio vs default |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| `acp_default` (no `_meta`) | 152,980 | 15,114 | 76 | −1.541% (`0.526907 → 0.511495`) | 1.007% | 1.00x |
| `acp_append` (`_meta.antigravity.systemPrompt.append`) | 168,150 | 0 | 222 | −1.565% (`0.511495 → 0.495846`) | 0.931% | **0.92x** |

- **Verdict:** **PASS (1.0x).** A 4x multiplier would have consumed ~6.7% of `gemini-5h` on `acp_append`, not 1.565%.
- `systemPrompt.append` was active on all 3 calls (model followed the appended instruction verbatim: `OK APPEND_OK`).
- **Prompt caching:** Within a session, Turn 2 with `systemPrompt.append` gets full prefix cache hits (`cachedReadTokens: 8957 / 11083`). Across *fresh* sessions, `acp_default` hit a cross-session cache on calls 2–3 (`7557` cached tokens each), while `acp_append` missed the cross-session default prefix cache because the system prompt tail differed.

---

## E2: Protocol capabilities, models & tier metadata

- `initialize` (`protocolVersion: 1`) returns:
  - `agentInfo`: `{"name": "Antigravity ACP Server", "version": "1.5.20"}`
  - `agentCapabilities._meta.antigravity`: `{"tier": true, "systemPrompt": {"append": true}}`
  - `agentCapabilities.sessionCapabilities`: `{resume, close, load, list, additionalDirectories}`
  - `agentCapabilities.promptCapabilities`: `{image: true, audio: false, embeddedContext: true}`
  - `agentCapabilities.auth`: `{logout: {}}`
  - `authMethods`: `oauth-personal`, `oauth-business`, `gemini-api-key`, `agent-platform`.
- `session/new` returns:
  - `sessionId`
  - `models.availableModels`: 27 models (Gemini 4 Neon/Carbon/Argon/Hydrogen, Orchestrators, Gemini 3.8 Flash, Claude Opus/Sonnet 5.5, GPT-OSS 120B)
  - `modes`: `default`, `accept-edits`, `plan`
  - `configOptions`: `model`, `thought_level` (`low`, `medium`, `high`, and `xhigh` on supported models), `mode`
  - `_meta.antigravity.tier`: `{"name": "Google AI Pro", "id": "g1-pro-tier", "upgradeUri": "..."}`
- `session/update` notifications: `agent_message_chunk`, `agent_thought_chunk`, `tool_call`, `tool_call_update`, `usage_update` (`used`, `size`), `session_info_update` (`title`), `config_option_update`, `available_commands_update`.
- `session/prompt` result: `stopReason` (`end_turn` | `cancelled`) + `usage` (`inputTokens`, `outputTokens`, `cachedReadTokens`, `cachedWriteTokens`, `thoughtTokens`, `totalTokens`).

---

## E3: MCP attachment (stdio & in-process loopback HTTP)

- **Stdio MCP:** `mcpServers: [{"name": "mu", "command": ..., "args": [...], "env": []}]` eagerly discovered `mu_ping` as `mcp_mu_mu_ping`, requested permission via `session/request_permission`, invoked `tools/call`, and returned `MU_PONG:hello_mu`.
- **In-process loopback HTTP MCP:** `mcpServers: [{"type": "http", "name": "muhttp", "url": "http://127.0.0.1:<port>/mcp", "headers": []}]` worked identically with zero extra subprocesses (`mcp_muhttp_http_echo` → `HTTP_ECHO:in_process_ok`). Supports custom `headers` for a per-process bearer secret on loopback.

---

## E4: Permission gating & built-in tool surface

| Tool | Triggered `session/request_permission`? | Deny worked? |
| :--- | :--- | :--- |
| `mcp_mu_*` (stdio & HTTP) | Yes (`kind: "other"`, `allow_once` / `reject_once`) | Yes |
| Built-in `run_command` | Yes (`kind: "execute"`, `allow_once` / `reject_once`) | Yes |
| Built-in `read_file` | **No** (auto-executed without asking) | N/A |

- Writing `{"permissions": {"deny": ["read_file(*)"]}}` to `.gemini/antigravity-acp/settings.json` and `.gemini/antigravity-cli/settings.json` did **not** prevent `antigravity acp` from executing built-in `read_file`.
- Unlike Claude Code (`--tools ""`), `antigravity acp` does not currently expose a flag to remove built-in tools from the model schema. Mutating/executing built-ins (`run_command`, edits/writes) are gateable via `session/request_permission`, while read-only built-ins (`read_file`) execute directly inside Antigravity.

---

## E5: Thinking levels, cancel, resume & unauthenticated error

- **Thinking level & model switch:** `session/set_config_option` (`configId: "model"`, `configId: "thought_level"`) succeeded mid-session; `thought_level: "high"` produced `thoughtTokens: 133` on `gemini-3.8-flash`.
- **Mid-tool cancel (`session/cancel`):** Cancelled an in-flight slow HTTP MCP call in 2.4s (`stopReason: "cancelled"`), propagated disconnect/cancel to the MCP server, and a follow-up `session/prompt` on the same session succeeded (`STILL_ALIVE`).
- **Cross-process persistence:** `session/list` returned the saved session (`sessionId`, `cwd`, `title`, `updatedAt`); `session/resume` in a fresh `antigravity acp` process restored memory (`BANANA-42`) with `0` replay notifications; `session/close` returned `{}`.
- **Unauthenticated `session/new`:** Returns JSON-RPC error `{"code": -32000, "message": "Authentication required"}`.
