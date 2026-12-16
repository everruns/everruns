---
type: Specification
title: "Sans-IO Turn State"
description: "Converging the two turn-loop implementations on one serializable state with pure transitions."
tags:
  - everruns
  - foundations
---
# Sans-IO Turn State

## Abstract

The turn loop was historically implemented twice: a mutable in-memory machine
and a serializable planner driven by the durable worker. They encoded the same
phases and transitions in different shapes, so semantics could drift.

The in-process runtime and the session actor now use the same turn driver and
serializable checkpoint. A worker that acquires a session lease can rebuild
the checkpoint by folding the session log. Both hosts inject the services
that perform I/O.

## Model and lifecycle policy

The host resolves one model snapshot for request preparation, tool validation
and end listeners. Dispatch reads live session authority again. Recovery
without a model phase resolves the capability chain from the stores.
The drive supplies the agent id for trace labels. The host reads the input
once for causal attribution and verifies it before reasoning.

`prepare_model` applies history and capability views. A recovered partial
answer can return here. `stream_model` owns provider attempts, streaming
checks, retries and provider-specific compaction. The accepted attempt
passes final guardrails before publication. `ModelPolicy` chooses a typed
continuation, so a capability cannot bypass a guardrail or close steering.

A `TurnCompletionGate` sees the candidate answer and the transcript from the
initiating input. Missing input yields no evidence. Built-in completion
requirements use the same contract and budget as host checks. Only the optional
[semantic reviewer](../../crates/core/src/host/turn_completion_check/semantic.rs)
calls a model. The host owns evidence selection, continuation budgets and recording. After terminal
effects the host runs configured user hooks and advisory `TurnEndListener`s.
Listeners can run again on recovery. They must deduplicate external work by
turn id. A failed listener leaves the outcome intact.

`RuntimeHostAdapter` groups authorities by scope. Session services, turn
policies, live reasoning control, cancellation and background emission are
typed dependencies. The session gate derives tool authority from the live session
even when a blueprint supplies the tools. A host can supply a fallback listener
for an enabled capability without exposing its privileged services to the registry.
Recovery retains distinct claim, checkpoint, partial
stream and provider journal contracts. A journal append alone cannot
authorize the execution or settlement of a side effect.

## When a turn can finish

The engine decides what to do with each model response before the host
reviews completion or closes steering. A retry after a truncated call keeps
the inbox open, even when the response contains no runnable calls. A provider
waiting on an external tool stays parked even at the request limit. Only a
candidate for completion can receive a completion review. When the review
allows completion, the host atomically takes pending input or closes steering.
This keeps a message sent during the review in the same turn.

Tool batches share [one interaction policy](../../crates/core/src/engine/interaction.rs).
A hard approval takes precedence over unattended question defaults. A lease
holder distinguishes suspension, retry and handoff from completion so it only
advances past concurrent resolutions after the turn has actually ended.

## Motivation

**Two representations drift.** Every change to turn semantics has to be made in
both places, and nothing detects when it is made in only one. The bug fixed in
#2937, a turn that died between the model call and the recording of its result
left state the host had to reconstruct by hand, is the shape of failure this
produces: the durable path had to re-derive knowledge that the in-process path
simply held in memory.

**Historically, atoms owned their I/O, so the machine was not the whole truth.** `ReasonAtom`
loads messages, calls the provider, emits events, and stores results;
`ActAtom` does the same around tools. What a turn "is" therefore lives partly in
the state machine, partly in whatever each atom did on the way through, and
partly in what the host persisted between steps. Reconstructing a turn means
knowing all three.

**The consequences compound at the edges.** Crash recovery, cancellation
mid-phase, sealing, and replay each need to answer "what had already happened?"
Historically each answered it separately, which is why the host turn state accumulated
fields (`llm_call_count`, `time_to_first_token_ms`, `final_answer_preview`) that
exist to reconstruct what the in-process path never lost.

## What sans-IO means here

A transition is a pure function of the state and the result being reported:

```text
(TurnState, TransitionInput) -> (TurnState, Vec<TurnEffect>)
```

The state machine never loads, stores, or emits. It *returns* what should be
recorded, and the host performs it. Three properties follow, and they are the
point:

1. **A turn is exactly its events plus a serializable state.** Resuming is
   deserializing, not reconstructing.
2. **One implementation, two hosts.** An in-process host applies effects
   immediately; a durable host persists the state and schedules the next step.
   Neither owns semantics, so they cannot disagree about them.
3. **The loop is testable without a provider or a database.** Transition tests
   are table tests over values.

## Non-goals

- Changing turn semantics. Every stage is behavior-preserving; a stage that
  changes what a turn does is a different change.
- Changing the private storage guarantees. Tool claims and async ownership
  require fencing even when the conversation log supports conditional appends.

## Whole-turn execution

Entry resets live reasoning effort, records the start and verifies the stored
input. The host drives the first reason directly. Each later model result carries
the workspace and blueprint that exposed its tools. Execution still checks
current host authority before dispatch. Completion conditions use the same
continuation budget and input events as the built-in review.

The live checkpoint and the log reader both use the same projection for model
calls, tool calls, usage and issues. The log reader owns deduplication and
deciding which committed event proves a step ran. Replaying a cached provider
receipt adds no model work. A partial final answer with no recorded usage
cannot establish a complete usage total.

The driver owns async jobs across steps. It passes the current request count
and steering handle into each step. Opening a native journal enables concurrent
lease renewal, including during a stalled request. Handoff suspends jobs and
preserves the journal for the next owner.

## Staged migration

Each stage is independently shippable and independently revertible. A stage that
cannot be verified against current behavior does not ship.

### Stage 1, the value (landed)

The migration began with a temporary serializable value in core and a
conformance test against the former mutable machine. That scaffolding was
removed once `everruns_core::engine::TurnExecution` became the only representation.

Nothing is rewired. The deliverable is a representation both hosts *could*
share, plus the evidence that it behaves identically.

### Stage 1b, one planner, two hosts (landed)

The planner moved out of the runtime in EVE-840 and now lives in
`crates/core/src/engine` behind the `engine` feature, then `InProcessRuntime::run_turn` was rewired onto it (EVE-842). The
in-process loop no longer decides reason-vs-act-vs-complete; it executes the host
operation each `TurnPlan` names and performs the returned `TurnLifecycleEffect`s.
`crates/everruns/tests/host/integration/engine_planned_turn_test.rs` carries the behavior-preserving
evidence and the restart-between-steps property.

### Stage 1c, one execution kernel, two hosts (landed)

The concrete Reason and Act algorithms, phase I/O values, post-act
helpers, scheduler, and infrastructure hooks live beside the planner in
`everruns-core` (`engine` feature). `everruns-core` retains the neutral `ExecutionContext`,
per-tool hook contracts, and injected service traits. Both in-process and
durable paths call the same host composition over these engine executors;
the default kernel contains no atom implementation or compatibility module.

### Stage 1d, one execution machine, two drivers (landed)

`everruns_core::engine::TurnExecution` owns state advancement as well as planning.
Drivers use typed reason and act transitions. Only the checkpoint and private
receipts cross a serialization boundary.
The retired per-step durable driver restored the checkpoint between activities. A cross-driver conformance test
(`crates/server/tests/worker_runtime/execution_conformance.rs`) still restores the machine
from a serialized checkpoint between every phase and compares it with the
continuous driver, which keeps `TurnExecution` serializable.

### Stage 2, fold in the durable bookkeeping (landed)

`TurnState` owns iteration, call counts, cumulative usage,
`previous_response_id`, first-token timing, and the final-answer preview in
one value that carries everything a resume needs. Hosts use the engine type
directly; no prefixed alias remains.

This is where the two representations actually converge, and it is the stage
that pays for stage 1.

An answer committed before its holder dies is completed from the journal without
running the model or tools again. Recovery retains the saved answer identity,
phase counters and elapsed turn duration. The answering phase counts once even
when its completion metrics did not commit; unavailable usage remains unknown,
rather than presenting a partial total as complete. The
[log fold](../../crates/core/src/host/turn_resume.rs) and
worker recovery regression
own this boundary.

### Stage 3, introduce effects (landed)

`TurnLifecycleEffect` carries transition-owned lifecycle recording. Both hosts
apply it through one host applier. Engine phases still emit phase-local events
through the injected `EventEmitter`.

### Stage 4, host-applied phase recording (landed)

Phase-local canonical events are expressed through `PhaseEffectSink` and
applied by the injected host emitter. They are applied immediately because
streaming deltas and tool progress are observable while a phase is still
running; buffering them in the post-phase transition would break streaming.
Post-phase lifecycle changes remain ordered `TurnLifecycleEffect` values on the
transition. Cross-driver tests compare plans, checkpoints, and lifecycle-event
order while restoring the durable driver after every phase.

### Stage 5, the durable host becomes a persisting in-process host (landed)

The [turn driver](../../crates/core/src/host/turn_loop.rs) runs the same
steps for both hosts. The actor commits progress to the log and the embedded
runtime keeps a parked checkpoint in memory. The checkpoint includes the
provider response ID needed for the next step.

## Success bars

- **Behavior-preserving.** For a fixed scenario, the emitted event sequence
  before and after each stage is identical. This is the primary bar; a stage
  that cannot demonstrate it does not ship.
- **No new representation.** `everruns_core::engine::TurnState` is the only turn
  state. Two copies of a field is the failure mode this work prevents.
- **Durable equivalence.** A test that discards `TurnState` at every step and
  rebuilds it from the serialized value must produce the same outcome as one
  that keeps it in memory (agentyk's
  `durable_host_replays_state_between_every_engine_step` is the model).
- **Revertibility.** Execution checkpoints remain the existing serialized
  `TurnState`; no database migration is required by the driver split.

## Alternatives considered

**Leave it.** The cost is ongoing: every turn-semantics change is made twice,
and the failures show up in the durable path under crash and cancellation,
the hardest place to notice them and the most expensive place to debug.

**Rewrite the durable path onto the in-memory machine.** Cheaper, and wrong:
the mutable machine cannot be persisted mid-turn, which is the durable host's
whole requirement.

**Adopt agentyk's engine wholesale.** Agentyk built this shape from scratch
(`knowledge/foundations/plan.md`, Phase 2) and has the design worked out, but
adopting it means adopting its `Agent`/`Session` model along with everything
core layers on top, identity, catalog, persistence, tenancy. The staged
migration takes the idea without the rebuild, and leaves the door open to
converge later.

## References

- `crates/core/src/engine/machine.rs`, the serializable turn execution
- `crates/core/src/engine/turn.rs`, planning and work accounting
- `crates/core/src/engine/execution/`, the model and tool executors
- `crates/core/src/engine/phase_effects.rs`, live host-applied phase effects
- `crates/contracts/src/runtime/execution_context.rs` and `crates/contracts/src/runtime/tool_hooks.rs`,
  neutral contracts used by the engine and capability authors
- `crates/core/src/host/turn_strategy.rs`, client policy and ordered lifecycle effects
- `crates/core/src/host/runtime/mod.rs`, `InProcessRuntime::run_turn`, the engine-planned
  in-process loop (EVE-842)
- `knowledge/operations/durable-execution-engine.md`, the durable host this converges with
