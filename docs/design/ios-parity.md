# Desktop capabilities on iPhone and iPad

Compare the [desktop guide](../desktop-app.md). This document is generated from and verified against [`crates/mu-front/src/capability.rs`](../../crates/mu-front/src/capability.rs) and [`ios/rust/src/capability.rs`](../../ios/rust/src/capability.rs); any drift fails `cargo test --manifest-path ios/rust/Cargo.toml --lib`.

- **Supported**: an `ios/UITests` journey covers part of the capability.
- **Supported (bridge tests)**: Rust tests cover the underlying logic, not the UIKit interactions.
- **Supported (preference tests)**: [Swift tests](../../ios/Tests/DevicePreferencesTests.swift) cover defaults, persistence and preference logic, not the UIKit presentation.
- **Supported (manual check)**: check this UIKit behavior in the app; no automated test covers it.
- **Deferred**: genuine capability gap, ratcheted by `MAX_DEFERRED` so it cannot grow silently.
- **Platform-different**: intentional architectural difference rather than a missing capability.

For the low-level desktop action registry inventory, see [ios-actions.md](ios-actions.md).

## Conversation & Turn Control

| Capability | Status | Detail |
| --- | --- | --- |
| Send prompts and attachments | Supported | Send text and up to 4 image/file attachments from the composer. |
| Queue follow-ups and steer busy turns | Supported (bridge tests) | Queue follow-ups, take back newest queued draft, and steer busy turns. |
| Interrupt a running turn | Supported | Interrupt a running turn from the composer or hardware keyboard. |
| Retry an unanswered or aborted turn | Supported (bridge tests) | Retry an unanswered or aborted turn via `/retry` or keyboard shortcut. |
| Compact session context | Supported (bridge tests) | Compact session context via `/compact`. |
| Change thinking level | Supported (bridge tests) | Change thinking level from the composer selector, `/thinking`, or shortcut. |
| Search and switch models | Supported (bridge tests) | Search the model catalogue and switch models in the model sheet or via `/model`. |
| Switch to a saved @role | Supported (bridge tests) | Configure `@role` in Settings > Models and switch via `/model @role`. |
| Run host-expanded modes | Supported (bridge tests) | Run host-expanded modes from the command sheet and exit active modes. |
| Inspect and invoke skills and custom prompts | Supported (bridge tests) | Inspect host skills and plugins and invoke custom prompts via slash commands. |
| Run ad-hoc host shell commands (!cmd / !!cmd) | Supported (bridge tests) | Typed single-line `!cmd` includes shell output; `!!cmd` leaves it out. Pasted commands are messages. |
| Choose handoff model and see context impact in plan review | Deferred | Plan review sends `model: None` and omits the handoff model picker and context-fill warning. |
| Choose per-role models when entering plan mode | Deferred | Entering plan mode does not offer per-role model overrides (`entry_models`). |
| Persist unsent drafts and prompt history across restarts | Deferred | Unsent drafts and attachments survive app termination; prompt history stays in memory and does not. |

## Transcript & Inspection

| Capability | Status | Detail |
| --- | --- | --- |
| Fold and expand tool work in the transcript | Supported | Folded tool cards with real input/output, compact JSON and configurable work detail. |
| Toggle thinking visibility | Supported | Toggle thinking visibility per conversation and in Transcript & Status settings. |
| Copy and quote transcript blocks | Supported | Multi-block Select, Copy and Quote into the composer draft. |
| Select fine-grained reply units (sentence/word/code block) | Supported | Long-press a word in a reply, adjust the selection handles, then choose Copy or Quote. |
| Find text across the conversation | Supported | Find across conversation blocks (`⌘F` or toolbar). |
| Inspect child subagent transcripts | Supported (bridge tests) | Inspect bounded child subagent transcripts with live model info (plain-text rows). |
| Render add/remove diff colors in transcript tool cards | Supported (bridge tests) | Expanded change tool cards color added and removed lines and retain their `+` and `-` markers. |
| Syntax-highlight fenced code and tool output | Supported (bridge tests) | Highlight tagged code fences and successful file-read output by extension; unsupported languages and text over 64 KiB stay plain. |
| Preview prompt images and downloaded host files | Supported | Quick Look for prompt images and downloaded host files (`QLPreviewController`). |
| Quick Look directly on tool output blocks | Supported (bridge tests) | Long-press a tool card for Preview Output (retained text) or Quick Look on its host file (up to 5 MiB). |

## Approvals, Asks & Plans

| Capability | Status | Detail |
| --- | --- | --- |
| Approve or deny tool requests | Supported (bridge tests) | Read full approval previews and allow or deny inline. |
| Widen or persist permission rules inline at approval time | Deferred | No inline rule widening/persistence at approval time; edit rules in Settings > Permissions. |
| Answer structured agent questions | Supported | Answer structured single and multi-question asks in-line or in a sheet. |
| Step back to a previous question in a sequential ask | Deferred | No step-back control to revisit an earlier question in a sequential ask. |
| Review, refine, park or approve a plan | Supported (bridge tests) | Open full plan reviews and approve, refine, park or reject. |
| Browse parked plans and run /deliver | Supported (bridge tests) | Browse, refine and approve parked plans and run `/deliver` with confirmation. |
| Accept project MCP trust offers on connect | Deferred | No project MCP trust-on-connect prompt. |

## Supervision, Jobs & Terminal

| Capability | Status | Detail |
| --- | --- | --- |
| Inspect live background jobs, tail output and stop a job | Supported (bridge tests) | Compact job disclosure, live durations, retained output and stopping a job. |
| Stop all running background jobs at once | Deferred | Jobs must be stopped individually; no stop-all-jobs action. |
| Inspect todo progress | Supported (bridge tests) | Inspect live todo progress from the conversation progress sheet. |
| Attach to and interact with an agent-started PTY | Supported (bridge tests) | Native PTY screen with accessory key row, hardware keys, resize and confirmed close. |
| Scroll back through PTY terminal history | Deferred | Interactive PTY view has no scrollback or mouse input. |
| Inspect profile costs, tokens and provider limits | Supported | Inspect profile costs, tokens and provider limits via `/usage` or the inspector. |
| Filter usage by tab and date range | Supported | Switch between Limits, Cost and Tokens tabs and 24h, 7d, 30d and 90d rolling ranges in the usage view. |

## Sessions & Hosts

| Capability | Status | Detail |
| --- | --- | --- |
| Start, attach, observe, detach, restart and stop agents | Supported (bridge tests) | Start, attach, observe, detach, restart and explicitly stop host agents. |
| Browse, search and resume archived sessions | Supported (bridge tests) | Search and resume from the profile-wide session archive. |
| Rename, fork and rewind sessions | Supported (bridge tests) | Rename via `/rename`, fork via `/fork` and rewind with confirmation via `/rewind`. |
| Move an idle session between hosts | Supported (bridge tests) | Move an idle session between saved SSH connections through this device. |
| Create, list and cancel scheduled prompts | Supported (bridge tests) | Create, edit, pause, resume and remove scheduled prompts via `/schedule`. |
| Connect to multiple hosts and mu profiles | Supported (bridge tests) | Connect directly over SSH to multiple saved hosts and mu profiles. |
| Check and update mu and CLI runtimes on the connected host | Supported (bridge tests) | Check and install `mu` and CLI runtime (Claude Code, Codex, Antigravity) updates on the connected host from Agents. |
| Force-takeover a busy session | Deferred | No forced takeover (`jobs.take`) of a session controlled by another client. |
| List and start agents on second-hop [remote.NAME] hosts | Platform-different | Mobile connects directly over SSH to saved hosts; Settings > Remotes edits `[remote.NAME]` config without second-hop agent listing. |

## Files & Changes

| Capability | Status | Detail |
| --- | --- | --- |
| Inspect working-tree and branch diffs and quote lines | Supported (bridge tests) | Inspect working-tree and branch diffs and quote line ranges into the draft. |
| Browse host folders and preview files | Supported | Browse host folders and preview bounded host files. |
| Upload files to the host and download/share host files | Supported (bridge tests) | Upload photos/files up to 4 MiB and download/share/Quick Look host files up to 5 MiB. |

## GitHub Pull Requests

| Capability | Status | Detail |
| --- | --- | --- |
| List pull requests and inspect checks, reviews, threads, commits and diffs | Supported (bridge tests) | On wire 48 or later, browse PR feeds and search, and inspect checks, reviews, threads, commits and whole-PR diffs. |
| Comment on PR conversations/diff lines, reply/resolve threads and submit reviews | Supported (bridge tests) | On wire 48 or later, comment on conversations or diff lines, reply to or resolve threads, and submit reviews with host confirmation. |
| See and open the branch's linked PR directly from a session | Supported (bridge tests) | Tap the linked GitHub PR number by the session status; touch and hold for other links, if any. |
| Merge, auto-merge, update branch, or stack-merge/rebase PRs | Supported (bridge tests) | On wire 49 or later, merge or enqueue, manage auto-merge and branches, merge stacks bottom first, or ask the session's agent to rebase a stack. |
| Close/reopen, toggle draft/ready and edit PR title or body | Supported (bridge tests) | On wire 49 or later, close or reopen, convert to draft or mark ready, and edit the title and description when permitted. |
| Edit or delete posted PR comments | Supported (bridge tests) | On wire 49 or later, edit or delete eligible conversation comments and your pending line comments. |
| Dismiss submitted PR reviews | Supported (bridge tests) | On wire 49 or later, tap an eligible review, give a reason and confirm dismissal. |
| Inspect CI check logs and rerun failed checks | Supported (bridge tests) | On wire 49 or later, search or copy log tails for failed or cancelled GitHub Actions jobs and re-run failed checks with write access. |
| Find in PR diffs, toggle split/whitespace, mark viewed and jump commits/threads | Supported (bridge tests) | Find across files, jump between threads, hide whitespace and compare side by side on wide iPad; scoped diffs and viewed marks need wire 49. |
| Paginate pull request lists beyond the first page | Supported (bridge tests) | On wire 49 or later, scrolling to the end of a PR feed or search loads the next page when available. |

## Settings & Notifications

| Capability | Status | Detail |
| --- | --- | --- |
| Manage provider API keys, ChatGPT sign-in, custom endpoints and gateway | Supported (bridge tests) | Manage provider API keys, ChatGPT sign-in, custom endpoints and gateway sign-in. |
| Manage model roles and model sets | Supported (bridge tests) | Manage model roles, failover chains, import/refresh and model sets. |
| Configure web search backend | Supported (bridge tests) | Configure web search backend and keys. |
| Manage MCP servers and OAuth sign-in | Supported (bridge tests) | Import, add, edit, remove, test and OAuth sign-in for MCP servers. |
| Inspect and edit memory files, notes and history | Supported (bridge tests) | Edit memory files and profile settings, inspect patches and revert commits. |
| Configure permission mode and rules | Supported (bridge tests) | Configure defaults, rules, grants and current session permission mode. |
| Manage host dependencies and agent defaults | Supported (bridge tests) | Manage host dependencies and agent defaults (idle stop, approval timeout, compaction). |
| Inspect host diagnostics and effective config.toml | Supported (bridge tests) | Inspect host diagnostics, suggested fixes, GitHub reachability and redacted `config.toml`. |
| Customize appearance and text size | Supported (preference tests) | System/Light/Dark/Tokyo Night/Custom appearance and 3 text-size steps saved on device. |
| Use and rebind hardware keyboard shortcuts | Supported (manual check) | Hardware keyboard shortcuts with collision-checked rebinding and reset. |
| Show in-app alerts and haptics when agents wait or finish | Supported (preference tests) | In-app banners and haptics when agents wait or finish a turn. |
| Deliver OS push notifications while the app is backgrounded | Deferred | No OS push notifications while backgrounded, and no toggles for turn-failed, job-done or sealed-agent-locked. |

## Workspace

| Capability | Status | Detail |
| --- | --- | --- |
| Work across multiple sessions side by side (wide iPad / desktop) | Supported | Wide iPad (>=704 pt) supports sidebar plus two sessions or a side inspector; single scene. |
