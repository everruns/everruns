---
title: Built-ins Overview
description: Built-in harness types and capabilities that ship with Everruns. Harnesses define reusable behavior; Agent Sandbox Template bindings select compute.
---

Everruns ships with built-in **harness types** and **capabilities** that provide the foundation for agent sessions.

## Harnesses

A harness defines reusable session behavior: system prompt, default model, starter files, network
policy, and bundled capabilities. Every session is assigned a harness. An Agent
[Sandbox Template binding](/features/sandbox-templates/) independently selects the filesystem and compute
target for new sessions.

| Harness | Description | Capabilities |
|---------|-------------|-------------|
| [Base](/built-ins/harnesses/base/) | System essentials every agent needs | Compaction, error disclosure, tool-call repair, loop detection, approval guidance |
| [Conversation](/built-ins/harnesses/conversation/) | Default for dialogue, no workspace | Base + structured questions, agent memory |
| [Worker](/built-ins/harnesses/worker/) | Agents that do work | Base + files, shell, AGENTS.md, skills, memory, Dreaming, web search and fetch, image generation, tasks |
| [Coding](/built-ins/harnesses/coding/) | Software work on GitHub repositories | Worker + repositories, GitHub, code navigation; requires a full sandbox |

[Platform Chat](/built-ins/harnesses/platform-chat/) is a managed Agent bound to Worker.

![Built-in harness tree](../images/features/harness-tree.svg)

See the [Harnesses feature guide](/features/harnesses/) for harness selection, API management, and the prompt stack model.

## Capabilities

Capabilities are modular units that extend what an agent can do. Each can contribute tools, system prompt additions, and UI features.

Browse the full [Capabilities reference](/capabilities/) for the complete list organized by category.
