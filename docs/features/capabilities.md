---
title: Capabilities
description: Capabilities give an agent tools, system prompt fragments, and session state. Overview with links to the reference.
appliesTo: [platform, cloud]
---

A **capability** is a self-contained unit that extends an agent. Each capability can contribute three kinds of thing:

1. **Tools**: functions the agent can invoke during a turn.
2. **System prompt additions**: text prepended to the agent's prompt that teaches the model when and how to use those tools.
3. **Mount points**: files, directories, or session state the tools need to operate.

Agents *compose* capabilities. Enable as many as you need; leave the rest disabled. The runtime resolves capabilities in topological order (dependencies first) and concatenates their system prompt fragments in the order you configured them on the agent.

## Why capabilities, not just tools

A bare tool registration is a function with a JSON schema. Capabilities exist because real tools need more than that. To use `bashkit_shell` effectively, the agent needs both the `bash` tool *and* the prompt fragment explaining the sandbox model *and* the session filesystem (a dependency). Capabilities bundle those concerns into one enable/disable unit.

See [Why capabilities are first-class](/getting-started/concepts/#capability) for the full rationale.

## Where capabilities come from

| Source | ID format | Example |
|---|---|---|
| Built-in | `snake_case` | `web_fetch`, `session_file_system` |
| MCP server | `mcp:{uuid}` | `mcp:550e8400-...` |
| Registry skill | `skill:{uuid}` | `skill:550e8400-...` |
| Declarative | `declarative:{name}` | `declarative:research_pack` |

All four kinds participate in the same merge, dependency resolution, and tool-name prefixing. The agent doesn't care where a tool came from.

## Where to attach them

Capabilities can be attached at three layers, and the layers stack additively:

- **Harness**: defaults for every session that uses this harness.
- **Agent**: capabilities for this specific role.
- **Session**: extras for this one conversation.

See [Why three configuration layers](/getting-started/concepts/#turnagent) for how the merge works.

## System capabilities

About 35 capabilities are loop behaviour rather than tools: compaction, prompt caching, tool search, tool-call repair, loop detection, budgets, timestamps, the AGENTS.md and skills loaders. The harness supplies them, so they do not appear in the capability picker. The catalog marks them with `"tier": "system"`.

An agent can still change them. On the agent page, open **Advanced · Runtime** to give one its own settings or switch it off for that agent. In the API or `agent.toml`, add the capability to the agent with its config, or with `{"enabled": false}` to switch it off:

```json
{
  "ref": "compaction",
  "config": {
    "enabled": false
  }
}
```

Tool-call repair and error disclosure are locked: the loop cannot run without them, and the server refuses the switch. Model-specific ones, such as Claude message threads or Gemini stateless, follow the model and are shown read-only.

## Browse the catalog

The full list of built-in capabilities, organised by category, lives in the reference:

- **[Capabilities reference](/capabilities/)**: every capability with ID, tools, parameters, and dependencies.

## Do something

- [Equip an agent with tools](/how-to/equip-agents-with-tools/), the practical recipe.
- [Give an agent web access](/how-to/give-an-agent-web-access/), narrower task with network policies.
- [Customize an agent's runtime](/how-to/customize-a-harness/), pick a harness preset and tune it per agent.

## See also

- [Concepts](/getting-started/concepts/), the entity model in full.
