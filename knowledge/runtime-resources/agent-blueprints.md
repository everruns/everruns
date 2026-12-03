---
type: Specification
title: "Agent Blueprints"
description: "Pre-built agent definitions."
tags:
  - everruns
  - runtime-resources
---
# Agent Blueprints

## Purpose

Agent blueprints are code-defined specialist agents contributed by
capabilities. A blueprint encapsulates a prompt, private tools, model-selection
strategy, execution bound, and narrow configuration surface. A host delegates
through the normal subagent task interface without gaining access to the
blueprint's private internals.

Blueprints solve work that should use different tools, instructions, or model
economics from the parent agent. They are not persisted user-created agents and
do not introduce a second execution engine.

## Sources of truth

- [`crates/contracts/src/runtime/capabilities/mod.rs`](../../crates/contracts/src/runtime/capabilities/mod.rs)
  owns the blueprint model, capability contribution hook, and registry lookup.
- [`crates/capabilities/src/capabilities/subagents/mod.rs`](../../crates/capabilities/src/capabilities/subagents/mod.rs)
  owns discovery, invocation schema, task creation, and governed-depth
  behavior.
- [`crates/contracts/src/capability/definition.rs`](../../crates/contracts/src/capability/definition.rs)
  owns schema derivation from a Rust type (`json_schema_for`), shared with
  typed capability tool schemas.
- [`crates/contracts/src/runtime/session.rs`](../../crates/contracts/src/runtime/session.rs) owns persisted
  session blueprint references.
- [`crates/core/src/host/`](../../crates/core/src/host) owns runtime-agent assembly
  and execution for blueprint sessions.
- [`crates/integrations/src/github/`](../../crates/integrations/src/github) and
  [`crates/integrations/src/openrouter/model_scout.rs`](../../crates/integrations/src/openrouter/model_scout.rs)
  are current concrete examples. Their source, not this spec, owns prompts,
  tool lists, model names, and config schemas.
- [`crates/server/migrations/`](../../crates/server/migrations) owns exact
  persistence columns.

Do not copy Rust definitions, current registry entries, or JSON schemas into
this file. They are implementation details and change as new blueprints land.

## Design

Blueprints are contributed by capabilities rather than stored as a new
database entity. Enabling the contributing capability makes its blueprints
available to the parent session, subject to ordinary capability and subagent
policy.

A spawned blueprint session is a real durable session. It participates in the
same message, event, task, workspace, cancellation, recovery, and follow-up
infrastructure as an ordinary subagent. The difference is runtime-agent
assembly:

- an ordinary subagent inherits the parent's execution configuration;
- a blueprint session assembles its prompt, tools, model strategy, and
  iteration bound from the registered blueprint.

The session persists the blueprint identity and validated configuration so a
worker can reconstruct the same runtime after retry or handoff. Ephemeral
in-memory selection is insufficient.

## Model selection

Blueprints choose one of three strategies:

- fixed: the blueprint selects a model and the host cannot override it;
- default: the blueprint selects a default that its validated config may
  override;
- inherit: the blueprint uses the parent model.

The current enum representation and owned string types live in
`crates/contracts/src/runtime/capabilities/mod.rs`. Concrete model identifiers belong to each
blueprint implementation.

A spawn's helper key (`spawn_agent.model`, see
[model presets, Helper models](../foundations/model-presets.md#helper-models)) applies to
Default and Inherit blueprints; a Fixed blueprint refuses one before any model call.

Fixed selection is useful when specialist work has a known cost/quality target.
Default selection supports controlled operator choice. Inheritance is for work
that genuinely needs the parent's model characteristics.

## Configuration

Blueprint configuration is structured and validated against the blueprint's
schema before a child session is created. Config without a blueprint is
rejected. A blueprint with no schema accepts no arbitrary config.

A blueprint's config schema is derived from a typed Rust config struct rather
than hand-written, using the same derivation that backs typed capability tool
schemas. The struct is the single source of truth: field set, bounds, defaults,
and descriptions reach the spawning agent without a parallel JSON document that
can drift from the code enforcing it. Bounds a blueprint also applies at
runtime should be expressed once, as constants shared by the schema attributes
and the runtime clamp.

Validation is enforcement, not documentation. The spawn path rejects
out-of-range values and unknown keys before a child session exists, so a
declared bound constrains the host rather than merely advising the model.
Blueprint tools still re-check their own arguments: schema validation governs
what a host may configure, not what a child agent may ask its tools to do.

Configuration may select only behavior intentionally exposed by the blueprint.
It cannot replace the system prompt, inject new tools, bypass model policy, or
expand capability permissions.

Invalid, unavailable, or unauthorized blueprint IDs fail before creating a
child session or task.

## Discovery and invocation

The subagent capability contributes the available blueprint descriptions and
config summaries to the parent agent's instructions. Discovery is generated
from the active capability registry; this document does not keep a current
blueprint list.

Invocation uses the existing subagent target with optional blueprint and config
arguments. The exact tool schema is generated by the subagent capability and is
the authoritative caller contract.

When a blueprint is requested, the spawn path:

1. resolves it from the active capability registry;
2. verifies that its contributing capability is applied to the parent;
3. validates configuration;
4. creates a child session carrying blueprint identity and config;
5. records a subagent session task;
6. sends the initial instructions and follows normal foreground/background
   task behavior.

Follow-ups address the durable task/session. The blueprint definition remains a
stateless template; the spawned session owns conversation state.

## Tool privacy

Blueprint tools are instantiated only for the blueprint child's runtime. They
do not appear in the host's tool definitions and cannot be called directly by
the host.

Private does not mean privileged. A blueprint's tools cannot exceed the
permissions, connections, network policy, or secrets available through its
contributing capability and child execution context.

Tool definitions used for model inference and tool implementations used for
execution must come from the same fresh blueprint registration so they cannot
drift across retries.

## Events and tasks

Blueprint sessions emit the ordinary session, turn, assistant-message, and tool
events. No blueprint-specific event family is required.

The owning session task carries enough blueprint identity for clients to label
the specialist. Current snapshot fields are defined by the session-task source
and event payload types. Legacy `subagent.*` events are not part of this
contract; see [`events.md`](../execution/events.md).

## Security invariants

- Config is schema-validated and cannot override prompt or tools.
- Blueprint lookup is restricted to capabilities active for the parent.
- Private tools never enter the parent runtime.
- Model selection follows the blueprint strategy.
- Subagent depth, concurrency, timeout, cancellation, and resource governance
  apply unchanged.
- Child connections and secrets are resolved through normal scoped facilities.
- Durable retry reconstructs from persisted blueprint identity and validated
  config.

## Adding a blueprint

A new blueprint should:

1. live with the capability or integration that owns its tools and policy;
2. expose a focused description and the smallest useful config schema;
3. choose model strategy and iteration bounds intentionally;
4. keep host-facing tools empty when the capability is blueprint-only;
5. include registry, config-validation, runtime-assembly, and privacy tests;
6. document product-specific usage beside the integration when users need it.

The GitHub integration and model-scout capability linked above demonstrate two
current patterns without freezing their implementation into this spec.
