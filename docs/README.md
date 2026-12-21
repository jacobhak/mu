# mu docs

Start with [your first session](usage.md#your-first-session), then [open the same session from another device](remote.md#continue-the-same-session-from-another-device). On iPhone or iPad, you can [try the offline sample](../ios/README.md#try-it-without-a-mu-account) before [setting up an SSH host](../ios/README.md#set-up-a-host-for-ssh).

- [Using mu](usage.md): command line, models and thinking, steering, `/copy`, images
- [Reply picker](reply-picker.md): quote parts of a reply into your answer
- [Key bindings](keys.md): every shortcut, and how to rebind it in `[keys]`
- [Durable plans](durable-plans.md): park, list, refine and approve plans later; `mu plan`, `/deliver`
- [Background jobs](background-jobs.md): subagents that report back when done; the jobs panel (`Alt+J`) for jobs and other mu sessions
- [Detached runs](detached-runs.md): interrupting `-p`, `mu take`, `mu notify`
- [Scheduled prompts](schedule.md): send a prompt after a delay (`/schedule`)
- [Headless review](review.md): `mu review`
- [Ghost text](ghost-text.md): prompt prediction and the opt-in SmolLM engine
- [MCP servers](mcp.md)
- [Agent Client Protocol](acp.md): `mu --acp`
- [Remote use](remote.md): `mu agent`, `mu --attach`: the agent on one machine, the terminal UI on another; named remotes over ssh (`mu remote`); the agent, attach, session-source and helper contracts for programs that reach other machines
- [Remote contracts](remote-contracts.md): the versioned contracts a program that reaches other machines is built on (`mu contracts`)
- [Optional dependencies](dependencies.md): omp, pi, Claude Code, Codex, Antigravity, the prediction weights and MCP commands: `mu dependencies`, `mu doctor`, which gateway runs, and the host calls a front end uses
- [Providers](providers.md): API keys for Anthropic, OpenAI and Baseten, custom vLLM/OpenAI-compatible endpoints (`mu providers`), Sign in with ChatGPT, `mu auth`, `/login`, routing and thinking per provider, what needs a gateway plugin
- [Model roles](model-roles.md): what each role is for, and where to see and set them
- [Custom agents](custom-agents.md)
- [Modes](modes.md): plan mode and your own modes as markdown files: prompt, model, tool policy, exit actions
- [Memory](memory.md)
- [Web search and fetch](web.md): choosing a search backend; the `fetch` tool
- [Secrets](secrets.md): what mu redacts before storing or sending text, and what it does not protect against
- [Tool permissions](permissions.md): modes (`ask`, `edits`, `yolo`), rules, and the approval prompt
- [Desktop app](desktop-app.md): installing and using `mu-gui`: how it starts and quits agents, tiles and the palette, notifications, setup panels, the Settings window
- [Self-hosted iOS notifications](ios-push.md): development builds, broker setup, presence and device management
- [Config](config.md): `~/.mu/config.toml`
- [Tool experiment](tool-experiment.md): the `[experiment] tools` A/B test of a smaller tool set in real sessions
- [mu documents itself](self-documentation.md): `mu://`, these pages and generated references for the agent to read and search

Design and measurements: [`DESIGN.md`](../DESIGN.md). Ghost-text evaluation record: [`ghost-text/`](ghost-text/README.md). Desktop app principles: [`DESIGN.md`](../DESIGN.md#desktop-app).
