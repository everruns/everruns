---
title: Harnesses
description: A harness defines reusable behavior, defaults, and capabilities that agents and sessions extend.
appliesTo: [platform, cloud]
---

A **harness** is reusable runtime configuration: base instructions, a default model, starter files,
network policy, and a bundle of capabilities. Every session is assigned exactly one harness. Agents
and sessions then layer their own configuration on top. An Agent's
[Sandbox Templates](/features/sandbox-templates/) select where commands run without changing that
behavior.

:::note[Harness here does not mean the agent loop]
Elsewhere in the industry, "agent harness" usually names the loop that drives the model, the thing that assembles context, calls the LLM, and dispatches tools. Everruns describes itself as a *durable agentic harness engine* in that sense.

A **Harness** (the entity on this page) is not that loop. The loop is the runtime, and you never configure it directly. A Harness is the reusable configuration a session runs on top of.
:::

The split that matters is **sandbox versus behavior**:

| | Answers | Owns |
|---|---|---|
| **Sandbox Template** | "Where do commands run?" | Filesystem, compute target, containment, recovery, lifecycle |
| **Harness** | "How does this runtime behave?" | Base instructions, network access, capability bundle, default model, starter files |
| **Agent** | "What role am I playing?" | Instructions, domain capabilities, the agent's voice, Sandbox policy |
| **Session** | "What is true for this one conversation?" | Per-conversation extras, overrides, a tighter network policy |

A harness exists before any agent uses it, and many agents share one.

### Who points at a harness

Both an agent and a session carry a harness reference:

- Every **agent** holds exactly one `harness_id`. It is the harness that agent's sessions run on by default. On create, an agent inherits the organization's default harness unless you pass `harness_id` or `harness_name`; an explicit choice stays pinned.
- A **session** may name its own harness and override the agent's.

Precedence when a session starts, first match wins:

1. The harness named on the session request
2. The agent's harness
3. The organization default
4. The built-in fallback

So the same agent can be run on a different harness for one session without editing the agent, while changing it for good means updating the agent.

For the design rationale (why three configuration layers exist), see [Concepts](/getting-started/concepts/#turnagent).

## Built-in harnesses

Everruns ships four built-in harnesses, defined in code and addressed by name. A harness describes the
kind of work an agent does. Where its shell runs is a separate choice, made by the Agent's sandbox
policy. Each child inherits everything above it.

![Built-in harness tree](../images/features/harness-tree.svg)

| Harness | What it provides | Best for |
|---|---|---|
| [Base](/built-ins/harnesses/base/) | System essentials: compaction, error disclosure, tool-call repair, loop detection, approval guidance, tool search, budgeting | Custom harnesses that compose their own tools |
| [Conversation](/built-ins/harnesses/conversation/) | Base plus structured questions and agent memory. No workspace, no shell | Chat assistants, support bots (the default for new agents) |
| [Worker](/built-ins/harnesses/worker/) | Base plus files, a shell, AGENTS.md, skills, memory, [Dreaming](/features/dreaming/), web search and fetch, image generation, todo lists and tasks | Research, triage, integration, data and automation agents |
| [Coding](/built-ins/harnesses/coding/) | Worker plus repositories, GitHub, code navigation and a coding prompt. Requires a full sandbox | Software work on GitHub repositories |

See the [Built-in harnesses reference](/built-ins/harnesses/base/) for the exact capability bundle each one ships with.

### Choosing a harness

1. **Does the agent only talk?** Choose Conversation.
2. **Does it work with files, tools, the web or a shell?** Choose Worker.
3. **Does it change code in GitHub repositories?** Choose Coding, and give the Agent a sandbox policy that names a container or managed provider.

Worker needs no sandbox provider. Without an Agent sandbox policy it runs the managed Bashkit
Virtual Workspace, which runs Bash-like commands over a durable virtual filesystem. That suits
scripting, file work and light automation. It cannot install native packages, start processes or
servers, open ports or attach a terminal. When an Agent sandbox policy names a container or a managed
provider such as Daytona, E2B or Modal, that sandbox's shell replaces the Bashkit shell and the agent
gets real processes and packages.

When in doubt, start on the smallest harness that works and move the agent up when it needs more. A child harness cannot remove what its parent adds, so starting large means the agent carries tools it never uses.

Some common agents and their harness:

| Agent | Harness |
|---|---|
| Support bot, Q&A over a knowledge base | Conversation |
| Linear or GitHub triage, Slack assistant, research over MCP servers | Worker |
| Report generation, CSV clean-up, operations scripts | Worker |
| Agent that needs packages, builds or browser automation | Worker with a container or managed sandbox policy |
| Coding agent, PR reviewer that runs tests | Coding |

Coding rejects an Agent sandbox policy that only allows Bashkit, and a session on it fails with a clear
message when no full sandbox is available rather than quietly running on Bashkit.

Members can assign Base and Conversation. Worker and Coding include high-risk capabilities (the
shell and Web Fetch), so only organization admins can assign them.

The earlier built-ins (Bashkit Worker, Sandbox Worker, Worker Base and Generic) are retired. When an
organization upgrades, everything bound to them moves to Worker; see the
[harness upgrade notes](/framework/upgrade-notes/#harness-tree).

[Platform Chat](/built-ins/harnesses/platform-chat/) is a managed Agent on Worker. Introductions and conversation starters belong to Agents; harnesses describe reusable execution behavior.

## Naming

Every harness has two names:

- **`name`**: stable URL-friendly slug (`conversation`, `worker`). Unique per org. Use this in API calls, CLI, code.
- **`display_name`**: human label shown in the UI.

`name` format: `[a-z0-9]+(-[a-z0-9]+)*`, max 64 chars, no consecutive hyphens.

## How harnesses combine with agents and sessions

The system prompt is built from three layers, each wrapped in XML tags:

1. Harness capabilities (foundation)
2. Agent capabilities (role)
3. Session capabilities (per-conversation extras)

![Capability Hierarchy](../images/features/capability-hierarchy.svg)

The merge is associative: a chain of inherited harnesses produces the same `TurnAgent` as a single pre-merged harness.

### The base system prompt is optional

A harness bundles more than a prompt, capabilities, MCP servers, a default model, network access, and starter files. Because of that, the base `system_prompt` is **optional**. Omit it (or leave it empty) when a harness exists only to add capabilities or MCP servers on top of a parent: the effective prompt is then composed entirely from the parent harness, the agent, the session, and capability contributions. Empty or whitespace-only prompts contribute nothing, and if no layer contributes a prompt the agent runs with no base system prompt at all.

## Do something

- [Customize a harness](/how-to/customize-a-harness/), build your own as a base for many agents.
- [Equip an agent with tools](/how-to/equip-agents-with-tools/), add capabilities at the agent layer.

## See also

- [Built-in harnesses](/built-ins/harnesses/base/), reference for the shipped harnesses.
- [Sandbox Templates](/features/sandbox-templates/), configure Bashkit or managed Daytona compute independently of the harness.
- [Concepts](/getting-started/concepts/), entity model.
