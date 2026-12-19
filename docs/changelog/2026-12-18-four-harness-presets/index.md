---
title: Four harnesses, built into the code
description: Base, Conversation, Worker and Coding replace the stored built-in harnesses, and every one of them now runs on a plain agentd binary.
date: 2026-12-18
kind: improvement
significance: minor
products: [platform, cloud, framework]
surfaces: [ui, api]
links:
  docs: [/features/harnesses/, /built-ins/harnesses/coding/]
---

A [harness](/features/harnesses/) is now a preset in code, picked by name, and there are four of them:

- **[Base](/built-ins/harnesses/base/)**: only the loop itself (compaction, tool search, repair, budgets, timestamps).
- **[Conversation](/built-ins/harnesses/conversation/)**: Base plus asking the user and memory.
- **[Worker](/built-ins/harnesses/worker/)**: Base plus memory, files, tasks, web search and fetch, images and a Bashkit shell.
- **[Coding](/built-ins/harnesses/coding/)**: Worker plus repositories, GitHub, code navigation and helpers. It needs a sandbox, whose shell replaces Bashkit.

Bashkit Worker, Sandbox Worker, Worker Base and Generic are gone, and Data Analyst is no longer offered. Agents on the retired four move to Worker when the server starts, and anything the old harness gave them that Worker does not is written onto the agent, so nothing they could do before disappears.

The same four presets are what the framework hands out:

```rust
let harness = everruns::Harness::by_name("coding").unwrap();
```

and a plain `agentd` binary, with no control plane behind it, now serves every capability they name.
