---
title: Durable execution
description: "Why Everruns commits every step of agent execution to a replicated session log before acting on it, and runs each session as an actor: the guarantees that gives, and the trade-offs."
sidebar:
  order: 4
---

The word "durable" in "durable agentic harness engine" means a specific thing: **recorded execution state survives a process restart, so a turn can recover from its log**. This page explains why that matters, how it works, and what it costs.

## The problem

An agent turn looks simple from the outside, send a message, get a streamed response. Internally it's a chain of network calls that each take seconds:

1. Call the LLM provider.
2. Parse tool calls, dispatch them.
3. Wait for each tool to return.
4. Call the LLM again with the results.
5. ...repeat...

Anywhere in that chain, the process running the turn can crash, the container can be reaped, the network can blip. A naïve implementation loses all the work done so far and forces the user to retry. For a 30-second turn that already burned tokens, this is unacceptable.

## The mechanism

Everruns treats each session as an **actor** whose state is its event log. On the Platform that log lives in an [agentd](/sre/agentd/) shard: every message, model response, tool call and tool result is committed to the session's log, on one node or on two of a shard's three, before anything acts on it. A turn is never held anywhere else: the log is enough to pick it up again.

- Sending a message commits it to the session's log and makes the session's next turn owed.
- The shard activates the turn on an executor that offered it a free slot. The executor runs the whole turn: reason, act, reason again, until the model answers or the turn waits on a person.
- The executor writes each step to the shard under the turn's epoch, and the shard records the turn's end.

![Durable Execution Pipeline](../images/concepts/durable-execution-pipeline.svg)

Messages that arrive while a turn runs reach that turn before its next model call. A message that arrives just as the turn ends starts the next turn. A turn waiting on a person (a client-side tool, an approval, a question) holds no executor: the answer is committed to the log and the turn is owed again.

When an executor stops mid-turn, the shard sees its connection drop and activates the turn on another executor under a higher epoch. That executor reads the turn's part of the log and continues where it stopped. The application sees a momentary stall in the SSE stream, then it continues.

![Executor crash and takeover: executor A runs the session's turn under epoch 1 and commits each step to the shard, then crashes during a tool call; the shard sees its connection drop and reassigns the owed turn; executor B is activated under epoch 2, reads the turn's log tail, resumes the open turn (recorded results stand, the cut-off call is settled or rerun) and completes it. Writes from epoch 1 are refused, and a turn whose executors keep dying without progress is sealed after a few epochs.](../images/concepts/executor-takeover.svg)

The shard refuses writes from an earlier epoch, so an executor that lost the turn cannot change the session again. It cannot revoke an external request that was already sent.

Behind the shard's log sits the object store: the shard copies its log there every 10 seconds, and a shard whose disks are gone is rebuilt from it. What each failure can cost, with one or three nodes per shard, is on [Data plane (agentd)](/sre/agentd/#what-agentd-promises).

## Why a custom engine

The obvious alternative is Temporal (or Cadence, or Restate). Everruns deliberately built its own minimal durable execution instead: shards that keep each session's log in Raft-replicated memory with an object store behind it, and `everruns-durable`, a generic, published Rust crate (task queue, event log, schedules, retries, dead letter queue, circuit breakers) with no agent concepts, for the control plane's background work. The reasoning:

1. **Nothing central on the turn path.** A turn commits to its own shard and nowhere else, so adding shards adds capacity. A workflow engine in front of one database would put that database back on every step.
2. **The session is the unit.** Messages, events, workspace files, SQL databases and the turn's own recovery state live in the same log, committed together. There's no eventual consistency between "what happened" and "what was reported."
3. **Tight scope.** Everruns runs agentic workflows specifically, limited fan-out, short-to-medium duration, well-understood failure modes. We don't need the full Temporal feature set, and the operational surface area of a tightly-scoped engine is much smaller.

The trade-off: no language-agnostic SDK (the engine is a Rust library) and no visual workflow designer. For agent execution these are not missed.

## Guarantees

What durable execution gives you:

- **Recorded outcomes survive a crash.** If an executor dies, another executor resumes the turn from its log. A model response already recorded is not requested again, and an answer already recorded is not given twice.
- **Persisted tool results.** Tool calls are persisted by their result, not their attempt, so a tool whose result was recorded is not re-run. A call cut off before its result was recorded runs again only when that is safe: its tool declares it read-only or idempotent, or the call never started. A call that must run at most once does not start until its `tool.started` event is in the object store, so a call without one never ran. Any other unfinished call is recorded as interrupted and the model is told its outcome is unknown. Each call also carries an idempotency key that stays the same when it runs again, sent to MCP servers in the request's `_meta` as `io.everruns/idempotency-key`, so a server or gateway that honors it can drop the repeat.
- **One writer per session.** Epochs prevent an executor that lost the turn from committing its events. In-flight external effects still require the tool-specific safeguards below.
- **Authoritative history.** Reloading a session reads back the same persisted message sequence, which makes traces and exports authoritative.

What it doesn't give you:

- **Idempotence of side effects.** A tool that declares itself idempotent is run again after a crash, so if it POSTs to an external API it must make the repeat harmless, for example by forwarding the call's idempotency key (`ToolContext::idempotency_key`). An unfinished tool call with the default at-most-once declaration is not automatically replayed after a recorded start, but a crash after it acted and before its result was recorded leaves its outcome unknown.
- **Real-time latency guarantees.** Committing every step adds replication latency; streaming deltas are not committed. LLM latency often dominates a turn, but that does not make storage overhead negligible under every workload.

Earlier releases kept the session log in PostgreSQL and ran turns on leased workers (data plane v1). The guarantees above held there too; v1 is deprecated and will be removed, see [Move organizations from v1](/sre/agentd/#move-organizations-from-v1).

## Durability in the Framework

Rust applications that embed the [Framework](/framework/) share the execution
kernel, but must choose a hosting profile that provides the required recovery
boundary. `Engine::new()` retains sessions only for that Engine's lifetime.
Native `hosting::SqliteHosting` persists admission and session state; register
the exact agent builds and environment factories and run its supervisor for
independent recovery. External hosting supplies its own durable authority and
activation. Legacy `LocalConfig` storage has a weaker recovery boundary and is
not equivalent to native durable Engine hosting. See [Framework
Architecture](/framework/architecture/).

## Scaling

Each shard holds its sessions and runs their turns independently, so capacity grows by adding shards for sessions and executors for concurrent turns. The control plane's PostgreSQL stays off the turn path: it holds configuration and the summaries the data plane reports.

In practice, LLM provider rate limits tend to cap throughput long before agentd does.

## Further reading

- [The agentic loop](/explanation/agentic-loop/), what each step inside a turn looks like.
- [Architecture](/explanation/architecture/), how the control plane and agentd interact.
- [Data plane (agentd)](/sre/agentd/), what agentd promises and what a failure can cost.
