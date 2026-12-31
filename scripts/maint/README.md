# Maintenance bot

`scripts/maint/setup.sh [--profile NAME]` installs local systemd timers for nightly maintenance (03:30) and the weekly omp parity digest (Monday 05:00). The unit fetches `origin/main` on each run. Re-run setup after changing the unit. Releases have a separate timer (`scripts/release/setup.sh`); maintenance never installs or publishes a release.

`run.sh nightly|digest` starts the installed `mu -p --agent maint` in a disposable worktree. The [coordinator](../../.mu/agents/maint.md) runs local operations through `step.sh` and delegates to `maint-triage`, `maint-fixer` and `maint-digest` through `task`. It returns a decision and a public report. The supervisor holds the run lock, accounts for spend and publishes to GitHub. Set `MU_MAINT_DRY_RUN=1` to exercise the workflow without publishing, waiting for CI or advancing the digest cursor. Model calls are real.

The bot runs no checks of its own. CI checks its PR: `scripts/ci-checks.sh`, plus `scripts/upstream-checks.sh` (the model catalog and the gateway contracts against the pinned omp and pi releases), which CI runs whenever `upstream.toml`, the Cargo manifests, the gateways or `scripts/maint` change.

- A nightly run starts only when main's latest `check` run passed. A red or unfinished main is reported as blocked.
- New oh-my-pi and pi releases share `maint/omp-bump`. A newer release rebuilds the open PR from main; manual commits on that branch will be replaced. After opening the PR the supervisor waits up to `MU_MAINT_CI_WAIT_SECS` (default 3600) for its `check` job. When it fails, the coordinator gets the failed job logs and may send the fixer at them, for up to `MU_MAINT_CI_ROUNDS` (default 2) rounds, each pushed and checked again. A PR that is still failing gets `maint:red`.
- Auto-merge requires `auto`, a structured triage result with no behaviour change, a pin that resolved, no fix beyond [test or documentation changes](test-only.sh) and a passing `check` job; the supervisor squash-merges only the checked SHA. Anything else gets `maint:needs-review`. Unrelated findings get `maint:finding`.
- A blocked run (including a coordinator startup failure) reports `maint:bot-error`. If it had already committed a bump, and any fix to it, it also opens the bump PR for review.
- The digest posts `maint:digest` when there are changes worth porting.

The coordinator, fixer and digest use `openai-chatgpt/gpt-6.3-astra`; triage uses `openai-chatgpt/gpt-6-luna`. Sign in with `mu auth login openai-chatgpt` under the profile the bot uses; its ChatGPT plan must have access to both models.

Configuration: `~/.mu/maint/config.env`. The monthly budget (`MU_MAINT_MONTHLY_USD`, default 40) must cover the run caps: $1 for coordination plus the specialist allowances (`MU_MAINT_TRIAGE_USD` 1.50 and `MU_MAINT_FIX_USD` 5 nightly, plus `MU_MAINT_FIX_USD` per CI fix round, `MU_MAINT_DIGEST_USD` 2 weekly). mu counts returned task costs toward `--max-cost`; an in-flight call can exceed the cap. See `~/.mu/maint/runs/` for the decisions, stderr, step output and failed CI logs.

`bump.sh` resolves the new lockfile on an `offload` worker. Run `scripts/smoke.sh target/release/mu` manually to check a live gateway. Select a model with `MU_SMOKE_MODEL` or list preferred models in `MU_SMOKE_MODELS`. Run `scripts/smoke-runtimes.sh target/release/mu` manually for live Claude Code and Antigravity checks.
