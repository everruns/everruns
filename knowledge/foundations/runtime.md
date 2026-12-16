---
type: Specification
title: "Runtime Specification"
description: "The supported low-level execution host contract."
tags:
  - everruns
  - foundations
---
# Runtime Specification

## Abstract

`everruns-core` (`host` feature) is the low-level execution host and the only host boundary
below the Framework. The application-facing entrypoint is the `everruns` crate
and the Everruns Framework; its purpose and terminology are owned by
[knowledge/framework/](../framework/).

It lets embedders run sessions inside their own process without the durable
execution engine, data plane, or control-plane server. It also owns
the reusable host-phase execution contract that agentd executors and
custom-worker hosts use for `input -> reason -> act`.

The host module composes the same core `engine` phase algorithms and capability
resolution path as the worker, so embedded execution stays behaviorally aligned
with durable execution.

## Goals

1. Preserve a supported low-level public crate for in-process execution.
2. Let embedders supply their own `HostComposition` with custom capabilities,
   LLM drivers, and built-in harness templates.
3. Run without PostgreSQL, NATS, or the durable engine.
4. Ship batteries-included in-memory stores so common harnesses work without
   server internals.
5. Preserve the core turn contract (`input -> reason -> act`) and event/message
   shapes used elsewhere in the system.
6. Provide a supported host adapter contract so durable/server-backed execution
   can reuse runtime-owned phase orchestration.

## Stack use

Nested in-process delegation must fit ordinary thread stacks. Turn entry keeps
engine-loop state on the heap so entry wrappers do not embed and repeatedly move
that state on the caller's stack. The [nested delegation acceptance test](../../crates/everruns/tests/local/local_spawn_agent_runtime_test.rs)
guards the entry future footprint and exercises both background spawning and
foreground handoff.

## Position in the Stack

Core’s optional `host` module composes its `engine` module over the portable
kernel. The facade supplies concrete batteries; advanced hosts can inject their
own backends through the same contracts.

- `everruns-core` owns neutral per-turn contracts, capabilities, event
  types, and shared domain/runtime types. Contracts are grouped by execution
  concern (`tool_context`, `execution_loading`, `provider_resolution`,
  `session_files`, `durability`, and sibling modules), never in a catch-all
  service bag.
- `everruns-core` (`engine` feature) owns the abstract execution contract, serializable turn
  machine, Input/Reason/Act algorithms, phase values, portable execution hooks,
  tool scheduler, and pure turn planning.
- `everruns-core` (`host` feature) owns the shared turn driver,
  embedder-facing orchestration, in-memory stores, turn
  execution, store-backed snapshot/context loading, lifecycle and dependency
  probing, provider/driver resolution, command completion, runtime seeding
  helpers, reusable host-phase composition, and lifecycle-effect application.
- `everruns-durable` is a generic durable-execution engine (persistence,
  retries, task queue, schedules) with no agent or turn semantics and no
  `everruns-*` dependency. Turns do not run on it: the platform runs each
  session's turn on a leased session actor, through host's experimental
  `TurnBackend` seam (see
  [Execution Backends](../framework/execution-backends.md)).
- `everruns-server` remains the control-plane host and agentd the execution
  host. They adapt host effects, session leases and durable scheduling while
  owning retries and process boundaries.

## Public Contract

The public entrypoint is `InProcessRuntimeBuilder` in
`crates/core/src/host/runtime/mod.rs`.

### Builder responsibilities

The builder must allow an embedder to:

- Replace the `HostComposition`
- Register extra capabilities
- Register or replace runtime providers over protocol drivers
- Seed harnesses, agents, and sessions
- Seed workspace files
- Configure a credential-free default `ModelSpec`
- Optionally register `llmsim` for deterministic local examples and tests
- Swap the default in-memory stores for custom backends via `HostBackends`

`everruns-core` (`host` feature) also exposes `HarnessBuilder`, `AgentBuilder`, and
`SessionBuilder` as the supported embedder construction path for those seed
models. The core structs remain public data models and may still be constructed
directly, but embedders should prefer the builders so new optional core fields
can be defaulted inside the host crate instead of forcing every embedder to
update struct literals. `InProcessRuntimeBuilder::single_session(...)` is the
recommended compact path for the common one-harness, one-agent, one-session
runtime shape and records the generated session id for
`InProcessRuntime::default_session_id()`.

### Runtime responsibilities

`InProcessRuntime` must expose:

- `run_turn(session_id, input)` for one turn of execution
- `run_text_turn(session_id, text)` convenience helper
- `default_session_id()` for runtimes seeded with `single_session(...)`
- `load_context(session_id)` to inspect the assembled turn context without
  executing a new turn, including empty sessions before the first message
- `messages(session_id)` to inspect conversation history
- `read_file(session_id, path)` to inspect the in-memory workspace
- `events()` to inspect emitted runtime events

Each completed turn exposes a stable structured stop reason in addition to the
existing success/error fields, so embedders can distinguish normal completion,
provider token limits, runtime request caps, refusal, failure, and cancellation
without parsing provider strings.

### Host execution responsibilities

`everruns-core` (`host` feature) must also expose a reusable host contract for durable or
server-backed execution:

- `RuntimeHostAdapter`
- `RuntimeSessionLifecycle`
- `turn_entry_plan(...)`
- `execute_reason_activity(...)`
- `execute_act_activity(...)`

These APIs own phase-local orchestration, atom wiring, dependency blocker
handling, lifecycle event emission, and generic turn-strategy planning for
server-backed hosts.

The host execution contract is value-first (EVE-872): turn execution consumes
`everruns_core::ResolvedExecutionSnapshot`, a neutral, secret-free projection
of the effective harness → agent → session configuration, never stored
`Agent`/`Harness`/`Session` aggregates. `RuntimeHostAdapter::load_resolved_turn`
returns that snapshot plus the turn's message and MCP tool inputs; adapters
perform the platform projection (`ResolvedExecutionSnapshot::project`) so
missing, mismatched, or inactive records fail before host execution begins.
Session status mutation stays a separate host effect that exposes no session
record. A source guard (`crates/everruns/tests/host/integration/execution_contract_guard.rs`)
prevents the contract module from naming the record types again; the
`InProcessRuntimeBuilder` seeding APIs still accept records as host
configuration until they are separately replaced.

`RuntimeHostAdapter` also exposes an optional, per-session
`reasoning_effort_handle(session_id)` boundary (default `None`). When a host returns
a stable handle for a session, `ReasonAtom` re-reads it on every LLM step and
lets its value override the message-derived `controls.reasoning.effort` (still
gated by the model profile). This lets a tool change reasoning effort
mid-`run_turn` and have subsequent steps in the same turn observe it, instead of
only on the next turn. Hosts that do not override the boundary are unaffected.

`InProcessRuntime` implements `RuntimeHostAdapter` and uses the shared whole-turn driver.
Hosts supply model, tool and recovery services in typed groups. The host resolves
organization and session scope before tools receive these services. Atom construction lives
in one place, host-side, so any improvement (tool-registry caching,
error semantics, hook ordering) flows to both embedded and durable hosts
automatically.

The host also owns one cloneable tool-context service snapshot per act
assembly. Every production `ToolContext` is derived from that complete
snapshot, then decorated only with per-call metadata. Active built-in tools
declare hard service requirements, and host assembly validates the active
registry before reason exposes its definitions to the model. Missing services
are configuration errors that name the tool and service; deliberately
service-free tests may continue to use `ToolContext::new`.

Deployment-selected construction is a host concern. In particular,
`SessionFileSystemFactory` and its type-erased factory context live in
core’s optional `host` module; the default kernel retains the
`SessionFileSystem` effect contract and
the workspace-scoping adapter used by turn execution.

Host planning APIs:

- `TurnExecution`
- `ExecutionTransition`
- `TurnState`
- `ActPlan`
- `TurnPlan`
- `advance_after_act(...)`

There is no stateless compatibility planner. Every host retains an explicit
execution driver, so state advancement has one owner.

Terminal host plans carry the same structured stop reason. Durable hosts must
preserve it in the turn value returned to their downstream caller.

The planner contract is intentionally durable-agnostic. Runtime decides the
next semantic step; the host owns queueing, retries, scheduling, persistence,
and workflow resumption.

## Execution Semantics

`everruns-core` (`host` feature) must drive `everruns_core::engine::TurnState` and compose the
engine-owned phase executors.

Required behavior:

1. Store the input message in runtime message history before turn entry.
2. Emit `input.message` when a turn starts.
3. Resolve effective configuration by folding harness chain, agent, and session
   overlays via `AgentConfigOverlay`.
4. Resolve active capabilities from the effective overlay, not from the full
   platform registry.
5. Execute the same `ReasonAtom` and `ActAtom` implementations used by other
   runtime hosts.
6. Persist assistant messages and tool-result messages from emitted events so
   subsequent turns see the same history shape as the durable/server-backed
   runtime.
7. Platform workers must execute their per-phase host composition
   through `everruns-core` (`host` feature) instead of maintaining a separate execution loop in
   the worker crate: since the actor cutover they run a whole turn with
   core's turn driver and resume one with its log fold
   (`actor_runtime`).
8. Platform workers must use engine-owned turn planning for input, reason
   and act, steering continuation, dependency-blocked completion, and
   `waiting_for_tool_results` pause/resume.
9. Provider recovery must reuse the assembled reason input in place. It must
   not persist a second user message, schedule another act for already-completed
   tools, or discard provider continuation state that remains valid. Terminal
   transient exhaustion is reported as safe to resume from persisted history;
   permanent provider failures retain their precise decision.

## Shared Context Assembly

Context assembly is split by effect (EVE-905). `everruns-core` (`host` feature) owns every
store-backed step: multi-store loading, lifecycle/topology validation, message
queries and filters, model/provider lookup, credential-bearing driver creation,
and context inspection. Its public entrypoints are
`assemble_turn_context`, `assemble_turn_context_from_snapshot`,
`inspect_turn_context`, and `StoreTurnContextResolver`.

`everruns-core` owns only the deterministic projection and transformation
steps: `ResolvedExecutionSnapshot::project`, capability/overlay resolution,
locale projection, `TurnAgent` construction, and
`assemble_resolved_turn_context`. `ResolvedTurnContextInput` contains the
secret-free snapshot, filtered messages, safe model/provider identity, and an
opaque ready driver. It never contains persisted Agent, Harness, or Session
records, provider configuration, API keys, or base URLs.

`everruns_core::engine::ReasonAtom` accepts a preassembled context on normal host
paths. Its narrow `TurnContextResolver` fallback lets direct engine callers delegate preparation to
a host without importing stores into the kernel. Framework in-process and
durable worker paths must use this same split so hooks, retries, cancellation,
events, compaction, and continuation behavior remain aligned.

## In-Memory Stores

`everruns-core` (`host` feature) ships reference in-memory stores for public embedding:

- Session store
- Session virtual filesystem
- Session key/value + secret store
- Harness store
- Agent store
- Provider store
- Canonical event log and read-only message history projection

These stores are intended to make embedded execution usable out of the box.

## Custom Backends

Embedders that need persistence across process restarts may supply their own
backend bundle through `HostBackends`.

`everruns-core` (`host` feature) owns a small set of extension traits for mutable runtime
domain stores:

- `RuntimeHarnessStore`
- `RuntimeAgentStore`
- `RuntimeSessionStore`
- `RuntimeProviderStore`
- `EventLog` plus its `EventReader` half

These extend the corresponding core traits with the minimal write operations the
embedded runtime needs for:

- seeding harnesses, agents, sessions, and initial files
- configuring the runtime default model

Conversation persistence is intentionally different: accepted inputs and
assistant/tool outputs append once to the canonical `EventLog` through
`HostEventEmitter`. `EventHistory` rebuilds the read-only `MessageRetriever`
projection. There is no writable message-store backend and no dual-write path.
The optional `EventSink` observes already-finalized envelopes after commit; it
is never persistence.

`RuntimeSessionStore` also inherits the live capability mutation methods from
`SessionMutator`. A custom backend that wants to support
`InProcessRuntime::{activate_capability, deactivate_capability}` implements
atomic session-capability upsert/removal; backends that do not implement the
methods return the default unsupported error.

Live capability changes do not replace the `TurnAgent` in place. The session
overlay is the source of truth, and the existing per-boundary assembly path
rebuilds the prompt, definitions, executable registry, and hooks before the
next reason/act step. This preserves session identity and conversation history
and avoids two independently mutable copies of the runtime surface.

Use `HostBackends::in_memory()` for the all-in-memory default, then chain
`.with_event_log(...)`, `.with_storage_store(...)`, etc. to override individual
non-filesystem stores.

`HostBackends` also carries an optional
`connection_resolver: Option<Arc<dyn UserConnectionResolver>>`
(set via `.with_connection_resolver(...)`). When supplied, the runtime exposes
it through `ToolContext.connection_resolver` so connection-aware capabilities
(for example the Daytona integration) resolve user connection tokens lazily at
tool execution time. There is no in-memory default: a resolver implies a real
credential source the embedder owns. When unset, `ToolContext.connection_resolver`
stays `None` and connection-aware tools fall back to their own guidance
(session secret, then "connect the provider"). See
`knowledge/integrations/user-connections.md` for the connection model the resolver
serves.

Session files are a platform service: `HostComposition` carries a
`SessionFileSystemFactory`, and the runtime always resolves the concrete
filesystem from that factory before seeding files or executing turns. Embedders
can choose `InMemorySessionFileSystemFactory` (default),
`RealDiskSessionFileSystemFactory` (rooted at a host directory; honours
`.gitignore` for grep), or a custom future factory such as S3. See
`knowledge/runtime-resources/file-store.md` for the trait contract, path namespace, and the rule that
capabilities should consume the boundary rather than touching `std::fs` directly.

Factories that depend on host values receive them through
`SessionFileSystemFactoryContext`; the in-process builder accepts this context
and passes it to the selected platform factory before runtime seeding.

This keeps `everruns-core` storage traits read-oriented where they already were,
while making custom embedded backends a supported public path.

`everruns-core` (`host` feature) owns the public extension boundary for embedder-supplied
backends. The server's `worker_runtime` module keeps the server-backed host adapter
(`WorkerRuntimeHost`) that bridges control-plane storage into the runtime host
contract for control plane activities and custom-worker sessions.

### Canonical event log

Conversation persistence is the one backend with a single write path: the
canonical event log is the durable truth and message history is a rebuildable
projection of it. Embedders replace it by implementing the `EventReader` and
`EventLog` traits in `crates/core/src/host/events.rs` and supplying the result
through the event-log backend slot.

That pair is a supported public SPI, not an in-crate detail. A detached crate
outside this workspace must be able to implement both, including stable
snapshot pagination, from published paths alone, so the reader must be able to
inspect a read request's cursor, build a snapshot-pinned continuation, and
construct a result page. Construction is validated in one place so in-crate and
external implementations expose the same observable invariants: per-session
binding, monotonically increasing sequences that may contain gaps,
continuations pinned to the snapshot their first page captured, and polling
cursors that deliberately start a new snapshot. The log stays append-only;
there is no truncate, rewind, or mutation contract.

Besides the plain append, every log implements a conditional append: commit
only if the session's log still ends at the sequence the caller last saw (or is
empty), otherwise fail with a distinct sequence-conflict error that carries the
actual last sequence and writes nothing. The check is atomic with sequence
assignment, so of concurrent writers holding the same expectation exactly one
wins. This is the single-writer-per-session primitive, with no external lock;
it is a required method so no backend can silently ignore the precondition.
The platform server offers the same operation over PostgreSQL
(`EventService::emit_conditional`), checking the stored tail under the
session's sequence-counter row lock.

`crates/everruns/tests/fixtures/external-consumer/event-log` is an
out-of-workspace implementation exercised by CI, so the SPI cannot silently stop being
externally implementable.

### Optional host-backend slots

`HostBackends` carries a uniform set of optional, additive backend slots that
the host forwards into `ActAtom` when present (see
`crates/core/src/host/runtime/mod.rs` and `crates/core/src/host/host.rs`):

- `session_task_registry`, persists background-tool / subagent / monitor task
  lifecycle (`everruns_core::session_task::SessionTaskRegistry`).
- `schedule_store_factory`, per-org `SessionScheduleStore` for local schedules
  and monitors.
- `platform_store_factory`, per-(org, session) `PlatformStore` for local
  session management and subagent spawning.

Each slot defaults to `None`; leaving it unset preserves the prior in-memory
behavior (the `RuntimeHostAdapter` method returns `None`). The slots are a
single, repeatable "optional backend slot" pattern so additional local backends
can be added without further runtime changes.

## Local Backends (`everruns::local`)

The Framework's opt-in `local` feature populates the optional host-backend slots
with local, file-backed implementations for embedded, single-process hosts.
The runtime stays generic and owns only the boundaries; durable local storage
choices live in `everruns::local` so library users do not assemble a second
runtime crate.

It provides SQLite-backed, restart-survivable stores,
`LocalSessionTaskRegistry`, `LocalScheduleStore`, `LocalPlatformStore`, plus a
`LocalProfile` (data dir / workspace / identity defaults), a composable
`LocalBackends` (which preserves a caller-supplied event bus and
`SessionFileSystemFactory`), and an optional `LocalRuntimeBuilder` convenience
wrapper. Task and message state persists to a SQLite file so a freshly-spawned
process can read, continue, and inspect tasks an earlier process started.

Schedules keep an extensible per-record metadata bag (name/color/kind/etc.) in a
local `metadata` JSON column rather than by widening the shared core
`SessionSchedule` primitive; the trait-level store surface is unchanged. See
`crates/everruns/src/local/` for the implementation and
`crates/everruns/tests/local/` for the
task-lifecycle, restart-survivability, schedule round-trip, composability, and
embedded-turn coverage.

Persisting a session schedule does not execute it by itself. Embedded hosts
that expose scheduled monitors explicitly start and retain
`LocalScheduleRunner` for the host lifetime. The runner atomically claims due
rows across SQLite connections, but only for the session ids the host reports
through `LocalSessionRunner::routable_session_ids`. Filtering happens before
due-ordering and the batch limit so inactive sessions cannot consume a batch or
starve deliverable work. The runner heartbeats live claims, recovers stale
claims, advances recurring cron occurrences in their IANA timezone, and
disables successful one-shots. It delivers the stored prompt through the host's
`LocalSessionRunner::deliver_occurrence`, which defaults to `send_message`;
storage never owns session execution. Failed deliveries retain the occurrence and diagnostic
error, then wait `claim_timeout` before retry so a disappearing route cannot
cause poll-rate claim churn. Shutdown stops new claims and waits for an active
delivery; forced abort leaves the lease for stale recovery. See `crates/everruns/src/local/`
for the public lifecycle API and tests.

Hosted and embedded recurring session schedules discard cron candidates at or
before the reference UTC instant. During a repeated IANA wall-clock hour, the
cron iterator may yield the other offset's already-past instant first; accepting
it would immediately make the schedule due again. The timezone still determines
the cron's wall-clock fields. Fixed-time regressions cover both occurrences of
the repeated hour in the hosted service and local store.

The session log is the record of a schedule: creating one appends `timer.set`
to the session, each delivered occurrence `timer.fired`, cancelling
`timer.cancelled`. `local_schedules` is the index the runner polls, and the
runner reconciles it with the logs before its first poll: a timer the index
lost gets its row back, a row behind the log catches up (so an occurrence the
log records is not delivered again), and an enabled row with no timer in the
log is written into it. This is step 3 of the actor-based design, where
timers are journal entries and any due-work index is derived from them.

This boundary provides at-least-once delivery across process failure. Atomic
claims prevent duplicate delivery by concurrent healthy runners, but a crash
after the host accepts the prompt and before SQLite commits completion can
retry that occurrence. Each occurrence therefore carries a stable admission
identity derived from the schedule, its trigger count and its due time. Hosts
with durable admissions (registered SQLite Engine hosting) admit it with
`send_with_id`, so a retry reopens the original admission and outcome and the
turn runs once; any committed outcome, a failed turn included, completes the
occurrence. Other hosts deliver it as an ordinary message and should keep
scheduled turns idempotent across that external-delivery window.

## Context and Capabilities

Effect-neutral capability contracts and built-ins live in `everruns-core`.
Environment-backed implementations live in focused integration crates and are
selected by the host's Cargo features.

`InProcessRuntimeBuilder::new()` starts from the core host’s neutral registry.
[`everruns::batteries::runtime_builder()`](../../crates/everruns/src/batteries.rs)
adds portable built-ins and the integrations selected by facade features, such
as filesystem, Bashkit, web fetch, and Lua. Both presets intentionally exclude
hosted Everruns product capabilities,
demos/tests, and capabilities whose tools require optional host backends such as
`platform_store`, `session_task_registry`, `schedule_store`, SQL databases,
provider credentials, or knowledge stores. Embedders that provide those
services can still build an explicit `HostComposition` and register the
larger platform capability set or any selected capability manually.

`everruns-core` (`host` feature) must provide the supporting stores those capabilities expect
through `ToolContext`, including:

- filesystem access
- session storage
- session metadata access/mutation
- memory store access
- message retrieval for context-management capabilities

This means capabilities such as filesystem tools, persistent memory, and
infinity context can run in-process as long as the runtime wires the necessary
backends.

## Model Resolution

The runtime requires a default model and resolves it through the canonical
`ModelSpec` + runtime `Provider` path. New embedders use:

- `InProcessRuntimeBuilder::provider(...)`
- `InProcessRuntimeBuilder::model_spec(...)`

Provider identity is an open string. The provider owns endpoint, headers,
async authentication, and its protocol driver; the model remains
credential-free.

These host entry points configure the default model:

- explicit `InProcessRuntimeBuilder::default_model(...)`
- helper configuration like `InProcessRuntimeBuilder::llm_sim(...)`

They convert into the same direct provider registry and execution path before a
turn runs. They do not retain a separate provider resolution algorithm or
driver semantics.

If no default model is available at build time, `build()` must fail with a
configuration error.

## Non-goals

This spec does not require runtime to own:

- durable workflow persistence schemas
- durable runners or queue/store contracts
- worker registration, polling, and heartbeat transport
- scheduler daemons for cron/due-time task discovery
- server route composition

Those remain separate concerns outside the runtime host orchestration contract.

## Validation

The in-process runtime contract is regression-tested in CI with the pure Rust
test binaries in `crates/everruns/tests/host/`.

- `crates/everruns/tests/host/integration/in_process_runtime_test.rs` proves embedded runtimes
  can execute turns, persist message history, seed files, and emit the shared
  event shapes without PostgreSQL or worker infrastructure.
- `crates/everruns/tests/host/integration/runtime_host_test.rs` proves the reusable host adapter
  contract drives `input -> reason -> act` planning and lifecycle state changes
  for server-backed or durable hosts.

## Source Index

- `crates/core/src/host/mod.rs`
- `crates/core/src/host/builders.rs`
- `crates/core/src/host/runtime/mod.rs`
- `crates/core/src/host/host.rs`
- `crates/core/src/host/in_memory.rs`
- `crates/core/src/host/backends.rs`
- `crates/everruns/src/local/` (Framework-local SQLite-backed host backends)
- `crates/everruns/examples/advanced/in_process_runtime.rs`
- `crates/everruns/examples/advanced/inspect_context.rs`
- `examples/weekend-concierge-host/src/lib.rs`
- `examples/weekend-concierge-host/src/main.rs`
- `crates/everruns/tests/host/integration/in_process_runtime_test.rs`
- `crates/everruns/tests/host/integration/runtime_host_test.rs`
- `crates/server/src/worker_runtime/runtime_host/mod.rs`
- `crates/core/src/runtime_context.rs`
- `crates/core/src/engine/turn.rs`
- `crates/core/src/host/composition.rs`
