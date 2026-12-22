# Desktop capabilities on iPhone and iPad

Compare the [desktop guide](../desktop-app.md). This document is generated from and verified against [`crates/mu-front/src/capability.rs`](../../crates/mu-front/src/capability.rs) and [`ios/rust/src/capability.rs`](../../ios/rust/src/capability.rs); any drift fails `cargo test --manifest-path ios/rust/Cargo.toml --lib`.

- **Supported**: capability works on mobile (verified by an executable Rust bridge test and/or an `ios/UITests` method).
- **Deferred**: genuine capability gap, ratcheted by `MAX_DEFERRED` so it cannot grow silently.
- **Platform-different**: intentional architectural difference rather than a missing capability.

For the low-level desktop action registry inventory, see [ios-actions.md](ios-actions.md).

## Conversation & Turn Control

| Capability | Status | Detail |
| --- | --- | --- |
| Send prompts and attachments | Supported | Send text and up to 4 image/file attachments from the composer. |
| Queue follow-ups and steer busy turns | Supported | Queue follow-ups, take back newest queued draft, and steer busy turns. |
| Interrupt a running turn | Supported | Interrupt a running turn from the composer or hardware keyboard. |
| Retry an unanswered or aborted turn | Supported | Retry an unanswered or aborted turn via `/retry` or keyboard shortcut. |
| Compact session context | Supported | Compact session context via `/compact`. |
| Change thinking level | Supported | Change thinking level from the composer selector, `/thinking`, or shortcut. |
| Search and switch models | Supported | Search the model catalogue and switch models in the model sheet or via `/model`. |
| Switch to a saved @role | Supported | Configure `@role` in Settings > Models and switch via `/model @role`. |
| Run host-expanded modes | Supported | Run host-expanded modes from the command sheet and exit active modes. |
| Inspect and invoke skills and custom prompts | Supported | Inspect host skills and plugins and invoke custom prompts via slash commands. |
| Run ad-hoc host shell commands (!cmd / !!cmd) | Deferred | No `!cmd` / `!!cmd` direct host shell execution from the composer. |
| Choose handoff model and see context impact in plan review | Deferred | Plan review sends `model: None` and omits the handoff model picker and context-fill warning. |
| Choose per-role models when entering plan mode | Deferred | Entering plan mode does not offer per-role model overrides (`entry_models`). |
| Persist unsent drafts and prompt history across restarts | Deferred | Unsent drafts, attachments and prompt history stay in memory and do not survive app termination. |

## Transcript & Inspection

| Capability | Status | Detail |
| --- | --- | --- |
| Fold and expand tool work in the transcript | Supported | Folded tool cards with real input/output, compact JSON and configurable work detail. |
| Toggle thinking visibility | Supported | Toggle thinking visibility per conversation and in Transcript & Status settings. |
| Copy and quote transcript blocks | Supported | Multi-block Select, Copy and Quote into the composer draft. |
| Select fine-grained reply units (sentence/word/code block) | Deferred | Selection is block-level; sentence/word/code-block reply picker and cross-block text selection are not offered. |
| Find text across the conversation | Supported | Find across conversation blocks (`⌘F` or toolbar). |
| Inspect child subagent transcripts | Supported | Inspect bounded child subagent transcripts with live model info (plain-text rows). |
| Render add/remove diff colors in transcript tool cards | Deferred | Edit/write diffs inside transcript tool cards render as single-color monospace (Changes and PR diffs are colored). |
| Syntax-highlight fenced code and tool output | Deferred | Fenced code blocks and tool output render without syntax highlighting. |
| Preview prompt images and downloaded host files | Supported | Quick Look for prompt images and downloaded host files (`QLPreviewController`). |
| Quick Look directly on tool output blocks | Deferred | Quick Look does not open directly from tool output blocks. |

## Approvals, Asks & Plans

| Capability | Status | Detail |
| --- | --- | --- |
| Approve or deny tool requests | Supported | Read full approval previews and allow or deny inline. |
| Widen or persist permission rules inline at approval time | Deferred | No inline rule widening/persistence at approval time; edit rules in Settings > Permissions. |
| Answer structured agent questions | Supported | Answer structured single and multi-question asks in-line or in a sheet. |
| Step back to a previous question in a sequential ask | Deferred | No step-back control to revisit an earlier question in a sequential ask. |
| Review, refine, park or approve a plan | Supported | Open full plan reviews and approve, refine, park or reject. |
| Browse parked plans and run /deliver | Supported | Browse, refine and approve parked plans and run `/deliver` with confirmation. |
| Accept project MCP trust offers on connect | Deferred | No project MCP trust-on-connect prompt. |

## Supervision, Jobs & Terminal

| Capability | Status | Detail |
| --- | --- | --- |
| Inspect live background jobs, tail output and stop a job | Supported | Compact job disclosure, live durations, retained output and stopping a job. |
| Stop all running background jobs at once | Deferred | Jobs must be stopped individually; no stop-all-jobs action. |
| Inspect todo progress | Supported | Inspect live todo progress from the conversation progress sheet. |
| Attach to and interact with an agent-started PTY | Supported | Native PTY screen with accessory key row, hardware keys, resize and confirmed close. |
| Scroll back through PTY terminal history | Deferred | Interactive PTY view has no scrollback or mouse input. |
| Inspect profile costs, tokens and provider limits | Supported | Inspect profile costs, tokens and provider limits via `/usage` or the inspector. |
| Filter usage by tab and date range | Supported | Switch between Limits, Cost and Tokens tabs and 24h, 7d, 30d and 90d rolling ranges in the usage view. |

## Sessions & Hosts

| Capability | Status | Detail |
| --- | --- | --- |
| Start, attach, observe, detach, restart and stop agents | Supported | Start, attach, observe, detach, restart and explicitly stop host agents. |
| Browse, search and resume archived sessions | Supported | Search and resume from the profile-wide session archive. |
| Rename, fork and rewind sessions | Supported | Rename via `/rename`, fork via `/fork` and rewind with confirmation via `/rewind`. |
| Move an idle session between hosts | Supported | Move an idle session between saved SSH connections through this device. |
| Create, list and cancel scheduled prompts | Supported | Create, edit, pause, resume and remove scheduled prompts via `/schedule`. |
| Connect to multiple hosts and mu profiles | Supported | Connect directly over SSH to multiple saved hosts and mu profiles. |
| Check and update mu and CLI runtimes on the connected host | Supported | Check and install `mu` and CLI runtime (Claude Code, Codex, Antigravity) updates on the connected host from Agents. |
| Force-takeover a busy session | Deferred | No forced takeover (`jobs.take`) of a session controlled by another client. |
| List and start agents on second-hop [remote.NAME] hosts | Platform-different | Mobile connects directly over SSH to saved hosts; Settings > Remotes edits `[remote.NAME]` config without second-hop agent listing. |

## Files & Changes

| Capability | Status | Detail |
| --- | --- | --- |
| Inspect working-tree and branch diffs and quote lines | Supported | Inspect working-tree and branch diffs and quote line ranges into the draft. |
| Browse host folders and preview files | Supported | Browse host folders and preview bounded host files. |
| Upload files to the host and download/share host files | Supported | Upload photos/files up to 4 MiB and download/share/Quick Look host files up to 5 MiB. |

## GitHub Pull Requests

| Capability | Status | Detail |
| --- | --- | --- |
| List pull requests and inspect checks, reviews, threads, commits and diffs | Supported | List open, review-requested, repo and search PRs and inspect checks, reviews, threads, commits and diffs. |
| Comment on PR conversations/diff lines, reply/resolve threads and submit reviews | Supported | Comment on conversations or diff lines, reply/resolve threads and submit reviews with host confirmation. |
| See and open the branch's linked PR directly from a session | Deferred | No linked PR badge or direct jump from an open session to its branch's PR. |
| Merge, auto-merge, update branch, or stack-merge/rebase PRs | Deferred | No merge, auto-merge, delete-branch, update-branch, or stack merge/rebase actions. |
| Close/reopen, toggle draft/ready and edit PR title or body | Deferred | No close/reopen, draft/ready toggle, or PR title/body editing. |
| Edit or delete posted PR comments | Deferred | No editing or deleting posted PR comments. |
| Dismiss submitted PR reviews | Deferred | No dismissing submitted PR reviews. |
| Inspect CI check logs and rerun failed checks | Deferred | No viewing CI check logs or rerunning failed checks. |
| Find in PR diffs, toggle split/whitespace, mark viewed and jump commits/threads | Deferred | No PR diff find, split/whitespace toggle, viewed-file marks, or per-commit/thread jumping. |
| Paginate pull request lists beyond the first page | Deferred | PR lists show only the first page with no next-page pagination. |

## Settings & Notifications

| Capability | Status | Detail |
| --- | --- | --- |
| Manage provider API keys, ChatGPT sign-in, custom endpoints and gateway | Supported | Manage provider API keys, ChatGPT sign-in, custom endpoints and gateway sign-in. |
| Manage model roles and model sets | Supported | Manage model roles, failover chains, import/refresh and model sets. |
| Configure web search backend | Supported | Configure web search backend and keys. |
| Manage MCP servers and OAuth sign-in | Supported | Import, add, edit, remove, test and OAuth sign-in for MCP servers. |
| Inspect and edit memory files, notes and history | Supported | Edit memory files and profile settings, inspect patches and revert commits. |
| Configure permission mode and rules | Supported | Configure defaults, rules, grants and current session permission mode. |
| Manage host dependencies and agent defaults | Supported | Manage host dependencies and agent defaults (idle stop, approval timeout, compaction). |
| Inspect host diagnostics and effective config.toml | Supported | Inspect host diagnostics, suggested fixes, GitHub reachability and redacted `config.toml`. |
| Customize appearance and text size | Supported | System/Light/Dark/Custom appearance and 3 text-size steps saved on device. |
| Use and rebind hardware keyboard shortcuts | Supported | Hardware keyboard shortcuts with collision-checked rebinding and reset. |
| Show in-app alerts and haptics when agents wait or finish | Supported | In-app banners and haptics when agents wait or finish a turn. |
| Deliver OS push notifications while the app is backgrounded | Deferred | No OS push notifications while backgrounded, and no toggles for turn-failed, job-done or sealed-agent-locked. |

## Workspace

| Capability | Status | Detail |
| --- | --- | --- |
| Work across multiple sessions side by side (wide iPad / desktop) | Supported | Wide iPad (>=704 pt) supports sidebar plus two sessions or a side inspector; single scene. |
