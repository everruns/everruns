---
type: Specification
title: Committed shard event batches
description: Epoch event batches commit atomically with authority-assigned sequences and a bounded retry receipt after the protocol-4 ratchet.
tags:
  - data-plane-v2
  - durability
  - event-log
---

# Committed shard event batches

The shared Engine emitter owns held and background events. Held events have no
sequence and never reach a sink until the authority commits them. Agentd's ports
return canonical committed events only: they neither predict sequence numbers
nor overlay pending events on reads. An admitted steering input can advance the
journal while a batch waits without aborting the epoch or repeating its model call.

After every member can decode protocol 4 and the shard commits that format,
[`authority_batches.rs`](../../../crates/agentd/src/raft/authority/batches.rs) validates
scope, epoch and every terminal outcome before changing the journal. Each command
holds at most 128 requests and 4 MiB of encoded entries-array JSON, including
brackets, commas and string escaping. This fixed protocol-4 budget aligns with
the existing bounded session-event page budget. A hard-stop counting writer
checks the byte limit before allocating the canonical semantic Value. Larger
EventLog calls are processed as ordered bounded
commands and can leave a committed prefix if a later command fails, as the shared
EventLog contract permits. A command assigns its sequences at replicated apply;
a conflicting terminal outcome changes nothing. Terminal identity comes from the
typed event payload; an absent context cannot bypass the terminal index, and a
context naming another turn is refused. A matching terminal outcome returns its
original canonical position.

Each session retains one latest receipt with its epoch, monotonic ordinal, batch
identity, request fingerprint and canonical positions. The semantic fingerprint
uses the Framework canonical digest, sorting nested object keys rather than
hashing typed HashMap iteration order. The retained receipt holds no event payloads.
An owned task serializes ordinal selection, proposal and result reads; cancelling
the caller does not release that serialization while its queued write is alive. A repeated identity
returns that receipt, including after the old events left the short deduplication
tail or the lease expired. A changed or superseded identity is refused before any
write; a new epoch starts its own ordinal sequence. Snapshots and moves preserve
the receipt. Forked sessions begin with fresh authority state. A read of replayed
positions loads only bounded requested ranges, including archived terminal events.

Readable range is not permission to emit a new command. An additive executor view
advertises the committed write format per shard; absent advertisements default to
legacy. The shard independently gates every proposal against its committed format.
Before format 4, ports await legacy single appends and return only actual committed
sequences; a failed compatibility batch may leave a prefix. A move to another shard
uses that shard's known format or legacy until refreshed. An old active-format
advertisement merely retains the safe compatibility path.

Large batch event content keeps the existing payload offload, and batches containing
an at-most-once `tool.started` retain the ship-first barrier. Feed and accounting
observe only newly committed events; returning a retry receipt creates no events.
The emitter's background method still awaits commitment internally; its transport
counter distinguishes a commit hidden behind work from a waited barrier.

## Qualification

The authority tests cover steering before commit, replay of an 80-event batch after
48 unrelated appends and lease expiry, zero-prefix terminal conflicts, terminal
replay, superseded or changed identities, ordinal gaps, foreign scope and snapshot
compatibility, semantic terminal identity and map-rich request reconstruction across
replicas and retries. Real Raft-backed ports test legacy fallback, independent leader
format refusal, provisional emitter state, canonical post-commit sink events and an archived
terminal replay alongside a newly committed event. A paused real Pipe proposal and
a dropped caller must still serialize the next batch under the next ordinal.
The mixed-version proof rolls the actual protocol-3 binary to protocol 4 with old
and new leaders, refuses a ratchet while an old voter remains, verifies no batch
receipt at active 3, and verifies receipt convergence after active 4. A post-ratchet input admitted
during an active slow provider call must retain one generation usage event per
started/completed call, complete its input and release the epoch with an empty inbox.

These tests preserve normal generation usage during live steering; they do not
claim exactly-once provider effects after a crash or implement the design's
separate pre-dispatch attempt reservation/unresolved protocol. The five-waited-
round-trip workload target requires measured fleet evidence; no throughput
improvement is inferred from batch count alone. See [design](design.md), [guarantees](guarantees.md) and
[testing](testing.md).

## Resource qualification

Admission to an owned batch task happens in the cancellable caller before spawning:
at most one such task can retain requests per epoch, and a canceled queued caller
creates none. Canonical hashing allocates a transient semantic Value for at most
128 prepared events and 4 MiB of encoded entries; raw payloads remain subject to
their existing prompt/blob paths and limits. Tests verify an oversized authority
batch never crosses the canonical-allocation boundary, exact UTF8/control/quote
escape counting, adapter byte/count chunk boundaries, and a rejected oversized
inline request leaving the journal untouched while a following large offloaded
prompt/output still commits. Resolved result payloads and preparation have their
own transient costs. Fleet RSS and apply latency still require measured workload
qualification; this cap alone is not a memory or throughput result.
