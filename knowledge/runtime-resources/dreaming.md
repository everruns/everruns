---
type: Specification
title: Dreaming
description: Background evidence-grounded consolidation into existing Memory file surfaces, independent of foreground compaction.
tags: [everruns, memory, dreaming, framework]
---

# Dreaming

Dreaming is background maintenance over completed experience. It neither
rewrites foreground history nor changes compaction checkpoints. Configuration
and validation belong to the [neutral contract](../../crates/contracts/src/runtime/dreaming.rs);
shared execution belongs to the [portable runner](../../crates/core/src/engine/dreaming/runner.rs)
and [host orchestration](../../crates/core/src/host/dreaming.rs).

## Boundaries

- A writable Memory identity is host-authorized. A pathname alone is insufficient.
- User-private evidence cannot be promoted into broader shared Memory.
- Inputs, existing notes, generated output, retries, and spending are bounded.
- The model has no tools. Notes must cite selected evidence and distinguish
  inference from observation. Citation validation establishes provenance, not entailment.
- Memory writes use operation-specific artifacts, preserving human edits.
  Reconciliation is expressed in new notes; global in-place rewriting is not implemented.
- Proposals remain in protected maintenance state, outside active Memory.
- Scope-level quotas are reserved atomically before a billable call. Unknown
  pricing fails closed when a dollar budget is requested. Reservations remain
  charged after uncertain failures.
- Output is persisted before file writes. Recovery repeats idempotent writes;
  a call lost before output persistence can be billed again.
- Payload-free generation observations feed existing usage/budget listeners; Memory evidence and output never enter those events.
- Maintenance claims are separate from foreground actor leases. Only bounded
  activity metadata may append outside a foreground epoch; task effects remain fenced.
- Automatic enqueue uses the advisory turn-end hook, not a transaction with the
  terminal event. Recovery covers queued work; a later turn or manual dream
  rediscovers experience if the process stops before enqueue.

## Availability

Worker includes Dreaming and its child harnesses inherit it. Agents and harnesses can configure Dreaming explicitly. Framework presets share the capability data, and each host authorizes writable Memory.

## Hosting

In-memory Engine state lasts for the process. SQLite hosting persists maintenance
and rediscovers due work through its supervisor. Platform workers share encrypted
PostgreSQL state through internal-only commands. Data-plane sessions use a
control-plane-owned external stream consumer: committed successful turns wake a
durable cursor, bounded evidence comes from the session's canonical log, and the
portable runner uses encrypted PostgreSQL state, current Memory authorization,
shared scope reservations and CP provider policy. Its wake and retry work is
bounded independently of config/feed ingestion. Task state and payload-free
activity observations go through the generic session APIs, preserving cancellation
and visibility on the session's shard.

Protocol 5 transfers maintenance ownership. The ratchet fences old executor
writes before the external owner reads retained opaque rows. Import receipts
precede revision-checked retirement on the shard; shared Memory reservations merge
once instead of resetting on migration. Old snapshot/WAL decoding remains lossless,
while agentd contains no maintenance runner or store adapter. New sessions and
old definitions are projected through the operator-owned capability catalog, so
native execution is replaced without making capability names part of agentd.

Turn counting resumes after the last turn the old owner counted. For a session
moved from v1 that turn can be in the history that stayed in the control plane,
so it is looked up there once the data plane's log is read; every turn in that
log is then counted. A turn found in neither history defers the session.

A session that may not write a configured destination has nothing to
consolidate. Worker's default is a person's private Memory, which sessions
started by triggers, channels or other agents lack. The external owner asks
before it loads any history and ends the pass; a refusal is never retried on a
timer. The cursor stays, so once the Memory exists the next completed turn picks
up the unread experience.

Embedded `/dream` commands kick local maintenance; the server queues work for its worker dispatcher. Durable hosts still need persistent wakeups. In-process review commands use
the same live Memory filesystem routing as remote workers, including directory
creation and artifact reads; workspace snapshots are not authoritative Memory.
Custom/DO hosts must provide a
persistent store, authorized Memory, and durable wakeups; volatile defaults are
not proof of durable support.

Legacy-to-authority cutover refuses dreaming configuration or retained maintenance
state: its import image cannot carry the jobs and Memory-wide reservations without
changing their ownership. This preserves the original authority instead of silently
resetting cursors or spending limits. See the [cutover boundary](../framework/local-authority-cutover.md).

## Evidence

[Runner tests](../../crates/core/src/engine/dreaming/tests.rs) own deterministic recovery
and isolation checks. The [real-model example](../../crates/everruns/examples/dreaming.rs)
and [eval cases](../../crates/everruns/examples/data/dreaming-cases.json) cover
retention and correction behavior. Public usage is in [Dreaming](../../docs/features/dreaming.md).
