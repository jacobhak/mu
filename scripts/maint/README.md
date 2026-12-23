# Maintenance bot

`scripts/maint/setup.sh [--profile NAME]` installs local systemd timers for nightly maintenance (03:30) and the weekly omp parity digest (Monday 05:00). The unit fetches `origin/main` on each run. Releases have a separate timer (`scripts/release/setup.sh`); maintenance never installs or publishes a release.

`run.sh nightly|digest` starts the installed `mu -p --agent maint` in a disposable worktree. The [coordinator](../../.mu/agents/maint.md) runs local operations through `step.sh`, diagnoses the logs and delegates to `maint-triage`, `maint-fixer` and `maint-digest` through `task`. It returns a decision and a public report. The supervisor holds the run lock, accounts for spend and publishes to GitHub. Set `MU_MAINT_DRY_RUN=1` to exercise the workflow without publishing or advancing the digest cursor. Local checks and model calls are real.

- A blocked run (including a coordinator startup failure) reports `maint:bot-error`. A confirmed baseline regression gets one `maint:s0` report with a link to a review PR if the fix passed verification. Neither proceeds to a bump.
- New oh-my-pi and pi releases share `maint/omp-bump`. A newer release rebuilds the open PR from main; manual commits on that branch will be replaced. A bump that needs review gets `maint:needs-review`, plus `maint:red` if still failing. Unrelated findings get `maint:finding`.
- Auto-merge requires `auto`, a structured triage result with no behaviour change, passing baseline and bump checks, and no adaptation beyond verified [test or documentation changes](test-only.sh). Live gateway, Claude Code and Antigravity checks are not required. The supervisor waits up to `MU_MAINT_CI_WAIT_SECS` (default 3600) for the PR's `check` job and squash-merges only the checked SHA. Failed CI or a timeout leaves the PR for review.
- The digest posts `maint:digest` when there are changes worth porting.

The coordinator, fixer and digest use `openai-chatgpt/gpt-6.3-astra`; triage uses `openai-chatgpt/gpt-6-luna`. Sign in with `mu auth login openai-chatgpt` under the profile the bot uses; its ChatGPT plan must have access to both models.

Configuration: `~/.mu/maint/config.env`. The monthly budget (`MU_MAINT_MONTHLY_USD`, default 40) must cover the run cap: $1 for coordination plus the specialist allowances (`MU_MAINT_TRIAGE_USD` 1.50 and `MU_MAINT_FIX_USD` 5 nightly, `MU_MAINT_DIGEST_USD` 2 weekly). mu counts returned task costs toward `--max-cost`; an in-flight call can exceed the cap. See `~/.mu/maint/runs/` for the decision, stderr and stage logs.

`check.sh` needs Linux `offload` workers matching the host architecture with `--arch` and `--fetch`. Workers build the non-GUI release, run CI and compile the gateway contract tests (`MU_MAINT_OFFLOAD_JOBS`, default 2). Each attempt has `MU_MAINT_STAGE_SECS` seconds (default 2400); worker failures retry once. The host runs the pinned omp and pi contracts without live provider calls. It then runs `bash scripts/smoke-chatgpt.sh target/release/mu`, which requires a successful native ChatGPT Luna artifact round-trip and the offline native TUI smoke (`tmux` and `python3`). The live probe uses the bot's existing mu home and profile sign-in without copying credentials.

Run `scripts/smoke.sh target/release/mu` manually to check a live gateway. Select a model with `MU_SMOKE_MODEL` or list preferred models in `MU_SMOKE_MODELS`. Run `scripts/smoke-runtimes.sh target/release/mu` manually for live Claude Code and Antigravity checks.
