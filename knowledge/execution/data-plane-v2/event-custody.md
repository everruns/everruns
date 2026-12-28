---
type: Specification
title: Immutable feed event custody
description: Original-position event history remains immutable across asynchronous processing, restore, move, deletion and incarnation changes.
tags:
  - execution
  - data-plane-v2
  - durability
  - security
---

# Immutable feed event custody

A transport acknowledgement proves that the control plane owns durable work. It
does not prove that deferred listeners or warehouse effects have read that work.
A pointer to the current session and sequence range is therefore insufficient:
a restore can reuse those sequences for different events, and placement can move
before the worker runs. The identity is the original feed position and history
branch, not event time or current organization placement.

Before sending a new pointer, the source copies its bounded range into checked
immutable packs and publishes a content-addressed batch manifest. The manifest
binds original source, incarnation, feed position, tenant, session, branch, range
and types. A small quorum-sealed prefix selects the winning manifest before HTTP
admission. Leader races may leave conservative pinned orphans; they cannot change
an accepted position's identity. Lost replies, partial acknowledgements and process
restarts reuse that winning manifest until its complete prefix drains. Non-event
batches retain their ordinary delivery path without new escrow objects.

The feed keeps metadata only. Copy and read use bounded pages, shared pack-sized
buffers, and bounded manifest metadata. One event larger than the ordinary page
budget remains valid and comes alone; the response declares its maximum canonical
public-row size separately from its exact HTTP envelope length. No whole prior
session or complete parsed history remains resident for custody. See
[`event_custody.rs`](../../../crates/agentd/src/stream/event_custody.rs) and
[`event_custody_write.rs`](../../../crates/agentd/src/stream/event_custody/write.rs).

A pointer can expand into many segments even when its wire body is tiny. Its
segment references therefore live in bounded content-addressed index pages; the
root keeps a single head hash. Each index page pins its packs before publication,
and the reader walks one metadata window at a time. Repeated bounded metadata
reads trade object-store I/O for bounded resident memory; walking backward from
the tail for each window can make whole-range metadata I/O quadratic in index
page count. One coalesced range
cannot permanently wedge delivery by overflowing a flat manifest. Ordinary feed
prefix selection measures encoded bytes on a blocking worker before cloning;
a giant Health record enters its separate streaming handoff. Custody enriches
only that owned prefix and the sender rechecks its final metadata-expanded size.

## Destructive transitions

An org restore first fences and freezes its source under incarnation, placement,
branch and pending-restore preconditions. New source mutations stop while its old
feed drains. A failed backend leaves a safely fenced, retryable restore, not a
swapped history with unread old pointers. Forwarding, copy replacement and deletion
also wait for the original source's pending event pointers. The guard includes
events already appended earlier in the same coalesced command before the outer tap
has emitted its pointer. A move can run its target while its frozen source retains
history awaiting acknowledgement. See
[`state_custody.rs`](../../../crates/agentd/src/state/custody.rs).

A whole-shard rebuild starts a new feed incarnation and abandons its old seal.
Pending tagged pointers in its restored state are rebound to that restored branch.
Previously accepted old-incarnation manifests remain independently readable. An
operator selecting historical state does not rewrite already accepted historical
custody. Staged restore and deletion fences are included in ship-before-reply
operations, and removed runtime state is reclaimed outside the Raft write lock.

## Private reader and retention

The fleet-authenticated reader requires the complete original context together.
The exact tenant is checked against the manifest entry. Pagination can narrow the
original range and types but cannot widen them. Any live fleet member sharing the
store can serve the immutable manifest after the original shard retires. It does
not require a current session, current organization placement, or current source
incarnation. A definitive object-store `NotFound` for the manifest is a semantic
miss, so a forged digest receives a bounded refusal rather than exhausting the
gateway's storage retry deadline. Transient manifest access failures, corrupt
manifests and missing referenced packs/indexes/payloads remain errors eligible for
retry. None of these paths falls back to mutable history or a legacy segment-cover
lookup.

Permanent custody pins protect every manifest's packs before the next archived
snapshot and beyond transport acknowledgement. Collection needs a separate explicit
completed-effects release or erase policy; no such physical erase is inferred
from feed Ack, current session deletion, or ordinary restore retention. This costs
retained object storage rather than unbounded resident parsed history. See
[segment packs](segment-packs.md).

## Rolling compatibility

New wire operations and branch-tagged pointers require the qualified protocol4
ratchet. Legacy unbound pointers must drain before finalization. Live old control
planes continue their synchronous pre-Ack path; the new source retains history
until that acknowledgement. New control planes withhold the prefix acknowledgement
for legacy pointers until bounded effects complete. They acknowledge immutable
references once durable work is admitted and later read the original plane.

Archived legacy pointers cannot acquire proven branch identity retroactively.
Replay fails closed for those pointers and for a control plane that lacks immutable
escrow support. Authentication, missing immutable objects and feature-cache gaps
never select a mutable fallback. This preserves an explicit migration boundary
instead of guessing history from timestamps. See the shared
[link contract](../../../crates/contracts/src/dataplane.rs),
[`node_control.rs`](../../../crates/agentd/src/cluster/node_control.rs), and
[control-plane protocol](cp-dp-protocol.md).

## Evidence

State tests cover lost replies, restart, partial acknowledgement, stale-incarnation
seals, competing restores, source copy replacement, legacy drain qualification and
the same-entry event/restore race. Store tests cover original-branch reads after
sequence reuse, wrong tenant and feed identity, missing-pack failure without
fallback, manifest corruption, permanent GC pins, bounded pagination and a valid
seventeen-MiB event and a single pointer spanning multiple index pages. HTTP envelope tests distinguish the row bound from exact body
length. A real-node gateway HTTP regression distinguishes a prompt unknown-digest
refusal from a transient manifest failure that retries to the original event; a
missing referenced pack remains unavailable. The control-plane companion tests its
own custody admission and reader.

## Bounded CPU and indexed range seeks

Normal producer prefixes are byte-counted before cloning. A process-wide
four-operation admission lane covers event paging, payload resolution, immutable
custody reads and flushes before materialization. Nested segment/context/blob
reads use a separate four-slot CPU lane acquired before fetching bytes; SHA and
JSON decoding retain that permit on their blocking task. Cancellation cannot
release a running task's admission. JSON sizing happens outside state guards;
a resident read clones at most one event per guard. Four materialized flush jobs
can retain fetched events through pack encoding. Legacy single-jumbo-row progress
is preserved, so bounded worker counts do not imply a new hard payload limit.

Index version2 stores at most128 segment references and31 binary jump links per
content-addressed page (128KiB cap). Each link remains transitively bound by the
root digest, entry branch and range; independent pagination seeks use logarithmic
metadata reads without a retained full-history index or mutable cursor token.
Version1 remains a compatibility reader. The first protocol4 publication must
include the complete version2 decoder with the other new protocol4 commands.

A flush captures history branch before asynchronous reads. After restore, a
late old-branch Stored cannot attach those bytes to reused sequence numbers;
protocol4 rejects it unless the exact reference is already retained (a no-op
retry). Current-branch storage may still drain during RevertPrepare. Deletion's
permanent fence remains authoritative. Active1..3 replay behavior stays unchanged.

Resident-event calibration still uses its existing JSON-size EMA and factor.
Two dedicated nonblocking worker permits admit sampled Event Arcs; busy samples
are skipped, rather than making Raft apply wait for JSON or queue payloads.
These CPU changes neither subtract new estimates from the unaccounted-memory
remainder nor change the soak threshold. Measurement/profiling remains required.
