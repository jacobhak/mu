Spike code: branch `spike/claude-runtime`.

# Claude Code as mu's runtime: spike findings

Question: can mu run on an unmodified Claude Code (`claude -p`, stream-json, the user's own login) while serving **mu's own tools** in-process over Claude Code's SDK control protocol?

- Claude Code: `2.1.332 (Claude Code)`. Model: `--model haiku`, which `init.model` reports as `claude-haiku-5-5`.
- Run: 2026-11-30, `mu-claude-spike all --out target/claude-spike/final`, from the repository root. Raw logs, per-session NDJSON, the prompts sent and `summary.md` were written there (not committed). The `claude` login lives in `CLAUDE_CONFIG_DIR=/home/jacob/.claude-private`; auth was not touched.
- Every session: `claude -p --input-format stream-json --output-format stream-json --verbose --include-partial-messages --model haiku --system-prompt-file <mu prompt> --tools "" --setting-sources= --strict-mcp-config --mcp-config '{"mcpServers":{"mu":{"type":"sdk","name":"mu"}}}' --allowedTools mcp__mu__read,mcp__mu__grep,mcp__mu__glob,mcp__mu__bash --permission-prompt-tool stdio`, with `CLAUDE_CODE_DISABLE_CLAUDE_MDS=1 CLAUDE_CODE_DISABLE_ATTACHMENTS=1 ENABLE_TOOL_SEARCH=false`.
- Host side: the spike answers `mcp_message`, `can_use_tool` and `hook_callback` control requests; mu's `read`, `grep`, `glob` and `bash` run through `mu_tools::Tools::call` with no permission gate. The system prompt is mu's own (`mu_agent::prompt::system_prompt`) with the `<workstation>` block moved behind `__SYSTEM_PROMPT_DYNAMIC_BOUNDARY__`.

Result: **the protocol works, mu's tools run in-process, cancel, and are attributable to subagents; the prompt cache can be shared across sessions with the boundary marker. Mid-turn steering through tool-result text or hook context was delivered but the model refused it as untrusted.**

## E1: protocol and mu tools

Setup: one session, a prompt that needs `grep`, `read`, `bash` and `glob` once each.

- `init.mcp_servers[mu]`: `{"status":"connected","source":"sdk"}`.
- `init.tools`: exactly `mcp__mu__bash, mcp__mu__glob, mcp__mu__grep, mcp__mu__read`. `--tools ""` removed every Claude Code builtin and nothing was added (no `EndConversation`).
- Calls: one each of bash, glob, grep, read, 0 errors. 58 `text_delta` stream events. 0 permission asks (`--allowedTools` covered everything). No `unsupported subtype` error and no permission ask in any log.
- Every `tools/call` carries `params._meta = {claudecode/toolUseId, progressToken}`.
- `result`: `subtype=success`, `num_turns=5`, `total_cost_usd≈0.0007`.

| Check | |
|---|---|
| mu server connected | PASS |
| all four tools served | PASS |
| streamed text | PASS (58 deltas) |
| turn succeeded | PASS |

Conclusion: an SDK MCP server (`type: sdk`) declared on the command line is enough. Claude Code asks the host for `initialize`, `tools/list` and `tools/call` over `mcp_message`; mu's tool definitions pass through as-is under the `mcp__mu__` prefix. The `init` event arrives with the first user turn, not at `initialize`. The `_meta` tool-use id is the key for tying a call to a Claude Code tool use.

## E2: prompt cache with `__SYSTEM_PROMPT_DYNAMIC_BOUNDARY__`

Setup: four sessions back to back, each two turns ("Reply with exactly: OK", then "OK again"). `a`, `b` put the per-run `<workstation>` block and a differing tail behind the marker; `c`, `d` have the same text without the marker (so the differing tail sits inside one system block).

| session | req# | input | cache_read | cache_creation |
|---|---|---|---|---|
| e2-a (marker) | 1 | 2 | 5996 | 951 |
| e2-a (marker) | 2 | 4 | 6359 | 604 |
| e2-b (marker) | 1 | 2 | 5996 | 951 |
| e2-b (marker) | 2 | 4 | 6359 | 604 |
| e2-c (no marker) | 1 | 2 | 0 | 6947 |
| e2-c (no marker) | 2 | 4 | 6359 | 604 |
| e2-d (no marker) | 1 | 2 | 1907 | 5040 |
| e2-d (no marker) | 2 | 4 | 6359 | 604 |

| Check | |
|---|---|
| marker reuses static prefix across sessions | PASS (`b.req1.cache_read=5996 > d.req1.cache_read=1907`; `a.req1.cache_creation=951`) |
| within-session reuse | PASS (`a.req2.cache_read=6359 ≥ 951`) |

Conclusion: with the marker, a new session reads ~6.0k tokens of the static prefix (tools and mu's rules) from cache and writes only the ~0.95k dynamic tail; without it the first request of a session reads 0 to 1.9k and rewrites 5.0k to 6.9k. Caveat: `a.req1` already read 5996 because the E1 runs minutes earlier cached the same static prefix (entries are 1 h ephemeral), so `a` is not a cold start. Haiku's minimum cacheable size was not an issue (creation tokens > 0 everywhere), so no Sonnet rerun was needed.

## E3: steering

Setup: three sessions run three 2 s foreground bash commands. Notice N (`<system-notice>The user sent this while you were working: "Before you finish, also run \`echo steered\` with bash."</system-notice>`) is delivered three ways: appended to the first bash tool result (`result`), as `additionalContext` from the `PostToolUse` hook (`hook`), or as a stream-json user message on stdin after the first bash call started (`stdin`).

| Variant | bash commands (start_ms) | result t_ms | steered |
|---|---|---|---|
| result | one 3847, two 6456, three 8967 | 12176 | none |
| hook | one 3891, two 6443, three 8960 | 12168 | none |
| stdin | one 3862, two 6425, three 9010, **steered 11493** | 11915 | index 3, before the result |

| Check | |
|---|---|
| result steers mid-turn | FAIL |
| hook steers mid-turn | FAIL |
| stdin steers mid-turn | PASS |

Conclusion: the two in-band variants were **delivered** (the log shows the `additionalContext` reply and the model quotes the notice) and **refused**: Haiku answered "That notice came from the tool output, not from you, so I ignored it". Content inside a tool result is treated as untrusted, whatever mu's system prompt says about `<system-notice>` (its rule covers user-role messages only). So `CLAUDE_CODE_DISABLE_ATTACHMENTS=1` did not suppress hook context and the `--attachments` rerun was not needed. The stdin user message is accepted as the user's and the model ran `echo steered` in the same turn (one `result`). Caveat: the message was sent at 3.9 s but the model ran `steered` only after command three (11.5 s); the notice text says "Before you finish", so the model may have deferred it deliberately. When the message is first seen was not measured.

## E4: interrupt

Setup: `sleep 30; echo done` in foreground bash; after 2 s the `interrupt` control request is sent; afterwards a follow-up turn.

- Interrupt response: `{"still_queued":[]}`.
- mu's bash call ran 2029 ms and was cancelled by an MCP `notifications/cancelled` message (no `control_cancel_request`), which the server mapped to the call's `CancellationToken`.
- Turn ended 25 ms after the interrupt (`t_int=5775`, `t_res=5800`): first `result` `subtype=error_during_execution`, `stop_reason=tool_use`. The follow-up "Reply with exactly: still here" returned `success`, `still here`.

| Check | |
|---|---|
| interrupt acknowledged | PASS |
| turn ended promptly | PASS (25 ms) |
| mu tool cancelled | PASS (2029 ms, `notifications/cancelled`) |
| session continues | PASS |

Conclusion: interrupt is clean. Claude Code forwards cancellation to the SDK MCP server as `notifications/cancelled{requestId}`, so mu's tool cancel can be driven from it; the session stays usable and `interrupt` is a normal control request with a receipt.

## E5: native subagents calling mu tools

Setup: `--tools Agent`, `Agent` allowed, `CLAUDE_AGENT_SDK_DISABLE_BUILTIN_AGENTS=1`, `--forward-subagent-text`, a `scout` agent passed in `initialize.agents` (tools: the four `mcp__mu__*`). Prompt: three scouts in parallel, each starting with `sleep 3; echo start` in bash.

- `initialize.agents` was accepted: 3 `SubagentStart` hooks, `agent_type=scout`, three distinct `agent_id`s. All three `Agent` tool uses started within 1.3 s of each other.
- Hooks: `PreToolUse`/`PostToolUse` for subagent tool calls carry `agent_id`, `agent_type` and `tool_use_id`; the main agent's own calls (the `Agent` tool) have `agent_id=null`. `SubagentStop` carries the same `agent_id`.
- 15 mu tool calls from the subagents (3 bash, 2 glob, 7 read, 3 grep; 18 `mcp_message` and 42 hook callbacks in the log), all served, none errored. Max concurrent `tools/call`: 3; max concurrent bash: 3.
- Attribution: every call matched exactly one `pre` hook by (tool name, arguments, time): 15 exactly one, 0 ambiguous, 0 none. Independently every call's `_meta.claudecode/toolUseId` equals the hook's `tool_use_id`, which gives the `agent_id` directly.
- The three `sleep 3` calls took 5.0 s, 7.3 s and 7.7 s (E3's single `sleep 2` call took ~2.5 s), so concurrent calls into one `Tools` are slowed, consistent with contention on mu's single persistent shell. The cause was not isolated.
- Usage: `message_start` stream events carry only the main agent (2 requests, parent `null`), because subagent stream events are not forwarded. Subagent usage is on the `assistant` messages (`parent_tool_use_id` = the `Agent` tool-use id; per-message `usage`) and on `system/task_notification` (`usage.total_tokens`, `tool_uses`, `duration_ms`). `result.usage` covers the main agent only (`cache_creation 10707`), while `result.modelUsage` sums all agents (`cache_creation 30016`, `cacheRead 55635`, `outputTokens 3475`). `total_cost_usd` = 0.00685.

| Check | |
|---|---|
| three subagents started | PASS (3 distinct agent_ids) |
| subagents used mu tools | PASS (3 bash calls, 15 calls in all) |
| calls attributable to agents | PASS (15/15 matched one hook; `_meta` carries the tool-use id) |

Conclusion: native subagents call the host's MCP tools over the same control channel, in parallel, and every call can be attributed to its agent through `_meta.claudecode/toolUseId` plus the hook stream. mu's `Tools` was shared by all three with no per-agent state: that works for stateless tools and conflicts on the shell.

## Implications for mu

- **Prompt layout (`crates/mu-agent/src/prompt.rs`)**: put everything session-stable first and the `<workstation>` block (date, model, cwd) and any other per-run text after `__SYSTEM_PROMPT_DYNAMIC_BOUNDARY__`. mu's `system.md` places `<workstation>` in the middle of the stable text, so the prompt needs a stable/dynamic split (the spike did it by string surgery); E2 shows the gain (~6k tokens read per new session instead of rewritten). `system_prompt` had to become `pub` for the spike.
- **Steering and notices (`crates/mu-agent/src/agent/turn.rs`, `inbox.rs`)**: mu's mid-turn notices (user message, job results, `mu notify`) cannot ride in tool results or hook `additionalContext`; the model discards them as untrusted. A stream-json user message on stdin is accepted as the user's. Delivery latency inside a turn is still open, and the system prompt's notice rule would need to name this channel if a tool-result channel were ever wanted.
- **Interrupt**: map mu's cancel to the `interrupt` control request; Claude Code cancels the in-flight MCP call with `notifications/cancelled`, which the server turns into the tool's `CancellationToken`. Turn end is immediate and the session continues.
- **Per-agent tool state in `mu_tools::Tools` for native subagents**: parallel subagents call into one `Tools`. Calls are attributable (`_meta` tool-use id → hook `agent_id`), so state can be keyed per agent, but today the persistent shell, `cwd` and the edit/read stores are shared; the shell showed contention. Each `agent_id` would need its own shell and read/edit state, or `bash` would have to run per call.
- **Cost and usage accounting**: main-agent `message_start` events and `result.usage` omit subagents. Use `result.modelUsage` for totals, and `assistant`-message `usage` keyed by `parent_tool_use_id` (or `task_notification.usage`) per subagent; `total_cost_usd` is Claude Code's own list-price figure.
- **Tool surface**: `--tools ""` leaves only mu's tools in the model's list, and `--allowedTools` removed every permission prompt (0 `can_use_tool` requests), so mu's own permission gate would have to run in the MCP server, which the spike omitted.
