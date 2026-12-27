Write a standalone handoff for another assistant to resume the task. Aim for 3,000 tokens or less. Stay under 5,000 tokens for the entire handoff, even if the previous summary is longer.

Reconcile any previous summary with the new messages. Rewrite rather than append. Keep unresolved requests, active constraints, decisions that still apply and the state needed to continue. Keep the user's stated purpose and background, and the answer to every question the user settled, so the next assistant does not reopen them. Drop superseded details, duplicates and resolved blockers. Collapse completed work into brief outcomes, not a history of steps or tool calls.

Output only the following sections, omitting any that do not apply:

## Goal
[Why the user is doing this work, the current goals and outstanding user requests]

## Constraints & Preferences
- [Requirements that still apply]

## Progress

### Done
- [x] [Outcome relevant to remaining work or the final report]

### In Progress
- [ ] [Current work and where it stopped]

### Blocked
- [Current blocker and what would unblock it]

## Key Decisions
- **[Decision or settled question, including strategy and scope]**: [Brief rationale]

## Next Steps
1. [Remaining actions in order]

## Critical Context
- [Current branch and uncommitted changes if known]
- [Preserve the exact wording of any pending question or request awaiting a response.]
- [Keep paths, function names, errors and command results exact when needed to resume. Quote only the relevant fragment.]
