---
type: Specification
title: "Harness Types Specification"
description: "The four code-defined built-in harness presets, inheritance, retired harnesses and selection."
tags:
  - everruns
  - harnesses
---
# Harness Types

Harnesses define reusable capability foundations. An agent selects a harness; a session may override it. Choose the smallest foundation that meets the task.

## Decision: four code presets (2026-12-18)

A harness is a kind of work, not a place to run it. Built-ins are four presets defined in code and addressed by name. Where the shell runs (Bashkit virtual workspace, container, managed provider) is not a harness choice: it comes from the Agent sandbox policy, so the old split into Bashkit Worker and Sandbox Worker described one thing twice. Single-parent inheritance has no capability subtraction, so each layer must answer one question and a child never carries something its siblings must not have.

- **Base**: what does every agent need to run reliably? The system set only.
- **Conversation** (Base): does the agent only talk? Adds structured questions and agent memory. No workspace, no shell. Still the org default for new agents.
- **Worker** (Base): does the agent do work? Adds files, a shell, project instructions, memory, Dreaming, skills, tool output handling, todos, tasks, web search and fetch, and image generation. It does not inherit Conversation, so dialogue extras stay opt-in. Without an Agent sandbox policy it runs the managed Bashkit Virtual Workspace; a container or managed-provider policy replaces the Bashkit shell with the sandbox's own.
- **Coding** (Worker): does the agent change code in GitHub repositories? Adds the coding prompt, repositories, GitHub, code navigation and delegation to a copy of itself. It requires a full sandbox.

Capability additions and configurations are owned by [the shared preset definition](../../crates/contracts/src/capability/presets.rs); do not duplicate its inventory here. Hosted labels, icons and the full-sandbox execution rule are owned by [levels](../../crates/server/src/harnesses/levels.rs). The public diagram is `docs/images/features/harness-tree.svg`.

## Execution rule

Coding is the only preset with an execution rule: a policy that only allows Bashkit is rejected, and a session with no container or managed template fails with a clear message. It never falls back to Bashkit silently, because an agent that expects real processes would misbehave. A custom harness inherits the rule of its nearest built-in ancestor ([queries](../../crates/server/src/domains/harnesses/queries.rs) `execution_rule`). Base, Conversation and Worker leave the sandbox policy free.

Agent writes are validated in [command validation](../../crates/server/src/domains/agents/command_validation.rs); session creation resolves the target in [session create](../../crates/server/src/domains/sessions/service/create.rs).

Worker and Coding include high-risk capabilities (the shell and web fetch), so assigning them is an admin action, as it was for Bashkit Worker. Plugin environment requirements map onto the presets: `workspace` and `virtual-shell` show as Worker, `sandbox` as Coding ([plugins](../integrations/plugins.md)).

## Retired harnesses

Bashkit Worker, Sandbox Worker, Worker Base and Generic are retired, and so are the Data Analyst and Coding harness examples (Coding is a built-in now). Reconciliation moves everything bound to a retired name (agents, sessions, triggers, custom child harnesses) onto Worker. A capability the old harness had that Worker lacks, or configures differently, is written into each moved agent, and an agent's own setting wins. An org default that pointed at a retired harness becomes Conversation, and agents that followed it are pinned to Worker so their behavior does not change. The rows are archived and tagged deprecated, never deleted, so stored references and historical accounting keep resolving. [Reconciliation](../../crates/server/src/setup/org_init/mod.rs) owns the transition and is idempotent and retryable; the tests in [level tests](../../crates/server/src/setup/org_init/level_tests.rs) show the expected result.

If a new managed name already belongs to a custom harness, reconciliation moves that custom slug to `<name>-custom` (with a numeric suffix when occupied). Preserve its ID, display name, definition, capabilities and bindings; never adopt it as a built-in or block startup on the name collision. Name-based callers must use the preserved custom slug afterward.

The harness examples catalogue is empty. Its list and adopt endpoints remain until harness CRUD is removed.

Web access, secrets/KV tools, arbitrary organization memory mounts, retrieval/citations and session scheduling are opt-in. Recurring agent execution belongs to Agent Triggers. Enforced budgets, permissions, cancellation and durable execution remain infrastructure guarantees at every level.

Filesystem access includes the server-managed agent and owner memory paths described by [memory](../runtime-resources/memory.md). Subagents are bundled in Coding and remain independently composable on other foundations. Ordinary children inherit their parent's harness and agent; blueprints supply specialist behavior. Existing depth and root-tree task limits apply. The task registry supplies monitoring, messaging, cancellation and waiting. Worker bundles [dreaming](../runtime-resources/dreaming.md); Coding inherits it. Background consolidation requires a host-authorized writable Memory destination.

## Shared framework definition

The hosted platform and application framework consume the same capability data. Hosted rows retain live parent relationships; framework constructors flatten that same chain. [Framework Harness](../../crates/everruns/src/harness.rs) exposes `base`, `conversation`, `worker`, `coding` (which requires an Environment with native processes) and `by_name`, which also resolves retired names to Worker. Optional integrations must still be compiled into the host. [Framework Harnesses](../framework/harnesses.md#binding-and-requirements) owns implicit compaction defaults and explicit custom-harness control.

## Default and explicit selection

An explicit session harness wins, then an explicitly selected agent harness, then the organization default, then the configured built-in fallback. Agents that inherit the organization default resolve it when a new session starts. Explicit bindings stay pinned. Custom organization defaults and embedder-provided defaults are honored.

## Inheritance

A harness has one parent. Resolution folds root to leaf at runtime and preview. Prompt fragments append; capability configurations override by ID; starter files override by normalized path; model defaults fall back through the chain. Execution environment selection replaces inherited compute attachments. There is no general capability subtraction, so parents must stay small.

System prompts are optional. Empty layers contribute no prose. Agent starter files retain the filesystem capability. Harness presentation fields are deprecated and backfilled onto Agents by the Platform Chat migration. Scoped MCP servers and network access compose through the existing overlay contract. [Config composition](../../crates/contracts/src/runtime/config_layer.rs) owns exact merge behavior.

## Built-in identity and lifecycle

Built-ins are addressed by their stable per-org name, never a hardcoded UUID. Database IDs are generated per organization. Reconciliation preserves IDs and synchronizes managed definitions at startup. Built-ins remain read-only; copying creates an editable custom harness.

Only the four presets are provisioned. Platform Chat is a separately managed Agent on Worker; its binding is independent of the organization default. Its owner-based authorization contract remains unchanged.

## Sources

- [Portable preset data](../../crates/contracts/src/capability/presets.rs)
- [Hosted harnesses](../../crates/server/src/harnesses/mod.rs)
- [Framework constructors](../../crates/everruns/src/harness.rs)
- [Organization reconciliation](../../crates/server/src/setup/org_init/mod.rs)
- [Session harness resolution](../../crates/server/src/domains/sessions/queries.rs)
