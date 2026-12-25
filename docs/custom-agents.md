# Custom agents

Custom agents are omp-format `.md` files in project `.mu/agents` or `.omp/agents`, and in `<profileHome>/agents` or the legacy `<ompAgentDir>/agents` (frontmatter `name`, `description`, `tools`, `model` as a list of `@role`/`provider/model`, `thinkingLevel`). `mu -p PROMPT --agent NAME` runs one; they also appear in the `task` tool.

## MCP servers

`mcp:` limits which [MCP servers](mcp.md) an agent may use. The agent does not start excluded servers or expose their tools or instructions to the model. Subagents inherit the parent's limit and can only narrow it.

```yaml
mcp: none              # no server (also `false` or `[]`)
mcp: [linear, github]  # these only (or `linear, github`)
mcp: "*"               # every server, the default when the key is absent (also `true`; quote the `*`)
```

An empty `mcp:` allows no servers. Names that do not match configured servers have no effect. In a list, only string entries are used.

`[task.agent_mcp]` in `config.toml` sets the same per agent name and replaces the agent file's `mcp:` or the built-in default. `scout` defaults to no MCP servers. An override can include a server's cached instructions in the scout's prompt, but does not change its read-only tool list.

```toml
[task.agent_mcp]
scout = ["linear"]
task = ["linear", "github"]
```

`--agent NAME` applies the limit to that run too.

## Built-in agents

mu ships the two agents a `task` call can name itself: `task` (a worker with every tool the run offers) and `scout` (read-only: `read`, `grep`, `glob`, `web_search`, `fetch`). A file named `task`, `scout`, `main`, `sub` or `review-lead` is ignored, because those names are reserved.
