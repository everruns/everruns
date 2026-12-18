---
title: Customize an agent's runtime
description: Pick one of the four harness presets, then tune what it gives an agent with Advanced · Runtime, agent capabilities and plugins.
appliesTo: [platform, cloud]
---

Harnesses are four presets in code: [Base](/built-ins/harnesses/base/),
[Conversation](/built-ins/harnesses/conversation/), [Worker](/built-ins/harnesses/worker/) and
[Coding](/built-ins/harnesses/coding/). You do not build your own. You pick the preset closest to the
work and shape the rest on the agent.

For the design rationale, see [Why three configuration layers](/getting-started/concepts/#turnagent).

## Pick a preset

Name it with `harness` when you create the agent:

```bash
curl -X POST http://localhost:9300/api/v1/platform/agents \
  -H "Content-Type: application/json" \
  -d '{
    "name": "research-assistant",
    "system_prompt": "You are a research assistant. Cite primary sources.",
    "harness": "worker"
  }'

# Or with the CLI
everruns agents create --name research-assistant \
  --system-prompt 'You are a research assistant. Cite primary sources.' --harness worker
```

An agent without a harness runs on Base. A session can run an agent on another preset for one
conversation:

```bash
everruns sessions create --agent research-assistant --harness coding
```

## Add what the agent needs

Instructions, capabilities, starter files, MCP servers and network access all go on the agent. They
are added on top of the preset:

```bash
curl -X PATCH http://localhost:9300/api/v1/platform/agents/agent_... \
  -H "Content-Type: application/json" \
  -d '{
    "capabilities": [
      {"ref": "web_fetch"},
      {"ref": "stateless_todo_list"}
    ]
  }'
```

Preview the merged result (prompt, tools, and what the harness contributes) before saving:

```bash
curl -X POST http://localhost:9300/api/v1/platform/agents/preview \
  -H "Content-Type: application/json" \
  -d '{"harness": "worker", "system_prompt": "You are a helpful assistant."}'
```

## Change or switch off a system capability

Every preset carries the same system set: compaction, tool search, tool-call repair, budgeting and
the rest. On the agent page, open **Advanced · Runtime** to give one its own settings or switch it
off for that agent. In the API or `agent.toml`, add the capability to the agent with its config, or
with `{"enabled": false}`:

```json
{"capabilities": [{"ref": "compaction", "config": {"enabled": false}}]}
```

Tool-call repair and error disclosure are locked on. See [Capabilities](/features/capabilities/).

## Share a bundle across many agents

What a custom harness used to do, a [plugin](/capabilities/plugins/) does now: it can carry skills,
MCP servers and hooks, and switch on built-in capabilities for every agent that installs it. Keep
role-specific behaviour on the agent.

## See also

- [Harnesses](/features/harnesses/)
- [Built-in harnesses](/built-ins/harnesses/base/), what each preset ships with.
- [Equip an agent with tools](/how-to/equip-agents-with-tools/), at the agent layer.
