---
type: Specification
title: Causal mutable projections
description: Session-owned resource and lease revisions prevent delayed feed histories from resurrecting obsolete control-plane mirrors.
tags:
  - data-plane-v2
  - consistency
  - resources
---

# Causal mutable projections

Transport positions order one source's accepted feed; they cannot order an old
source against a session that moved or restored. A session therefore owns a
monotonic mutation revision within a control-plane-authorized history branch,
copied through normal moves. Forwarding tombstones retain the branch with
their revision floor; a new branch may move back at a higher placement
generation without being compared to an obsolete branch's counter. A legacy
tombstone without a branch keeps its conservative floor, and sticky projection
mode is never dropped by a move. A rebuild or session restore creates a fresh
branch, treated as an opaque epoch and compared only by equality. Source
timestamps and larger revisions from a different branch cannot choose the
winning resource or lease. Within one branch and revision, generation must agree and a replay of a key must have the same payload digest. Conflicting
claims remain in custody for investigation.

After every voter can decode protocol four, a session may durably opt in only
when the control plane advertises the dedicated mutable feed endpoint. An
initial snapshot establishes its causal baseline. The mode is sticky across
moves and restores. If a control plane rolls back and the endpoint disappears,
the shard retains its feed rather than accepting an older endpoint's
acknowledgment. Once enabled, mutations require no per-write control-plane
capability request. Legacy oversized catalogs may still shrink before opt-in.

A branch cannot elect itself through the feed, even by sending a reset with a
larger revision. The control plane first acquires a durable, bounded per-session
probe ticket, then resolves that session through the currently registered
plane and a fresh directory ReadIndex. The CP authenticates that callback with
an org/session-bound, short-lived AES-GCM envelope under the registered plane's
wrapping key. It never needs the operator's private fleet credential, and an
other-plane key or mismatched org/session cannot authorize the callback. The
gateway alone uses its fleet credential for the internal reads and CAS.
A quorum CAS proves the exact
incarnation, generation, branch and revision. Only the current ticket may
commit the branch switch; activation then emits the complete baseline. Lost
replies repeat the same request receipt, and a concurrent restore or move
invalidates an old probe. Probe HTTP runs before organization, core-lane and
monetary transactions, so one unavailable session cannot hold those locks.

Initial opt-in and restored branches stay pending until that handshake.
Recovery intent uses an existing durable receipt field; a historical shard
below protocol four also freezes restored org sessions using the existing
placement field. An older decoder therefore preserves the fence instead of
silently discarding an additive field. After voter finalization a bounded
leader cursor automatically reconciles pending sessions. Cleanup and schedule
cancellation remain possible locally while pending, without emitting an
unauthorized mutable projection. Normal moves preserve the pending marker;
a new placement must pass its own exact CAS before activation.

A control-plane PIT restore cannot trust proofs restored with its tables.
Every preflight reads the live PostgreSQL postmaster/database identity tag and
the core transaction checks that tag again on its own connection. These tags
are equality tokens, never mutation clocks. A physical PIT or a new database
on the same server invalidates old proofs; the worker automatically re-attests
the current fleet. A logical restore into the same running database must first
invalidate proofs as described in [operations](operations.md#mutable-projection-recovery).
Current fleet proof, rather than the arriving archived record, chooses the
branch when the CP row is missing. Unstamped records from fleets advertising
recovery receive the same check; older fleets retain their legacy lane.

The control plane commits the causal receipt with the mirror mutation and
locks the owning session through that transaction. A snapshot reset creates a
durable floor: older or unstamped records cannot recreate a key absent from the
snapshot. Snapshot items may arrive before their reset; their equal-or-newer
receipts survive it. Resource removals and lease releases retain tombstones so
late earlier records cannot resurrect them. A newer reset can bypass an older
mutable record in backoff, allowing bounded receipt capacity to recover.

Catalog and snapshot byte budgets bound memory independently of entry count.
Mutations stage the touched entries and update exact encoded-size totals,
rather than cloning or serializing the complete catalog inside every Raft
apply. Periodic snapshots compact receipts; exhausted receipt capacity refuses
new keys until a newer baseline arrives.

Source: [mutable_projection.rs](../../../crates/agentd/src/mutable_projection.rs),
[mutable_catalog.rs](../../../crates/agentd/src/mutable_catalog.rs),
[data_plane_mutable.rs](../../../crates/server/src/storage/repositories/data_plane_mutable.rs),
[mutable_recovery.rs](../../../crates/agentd/src/mutable_recovery.rs) and
[CP reconciliation](../../../crates/server/src/domains/data_plane/mutable_recovery.rs).
Reducer, database and live-shard checks live in
[mutable_projection_tests.rs](../../../crates/agentd/src/mutable_projection_tests.rs),
[recovery races](../../../crates/agentd/src/mutable_recovery_tests.rs),
[feed_mutable.rs](../../../crates/server/src/domains/data_plane/tests/feed_mutable.rs)
and [mutable_projection.rs](../../../crates/agentd-testkit/tests/mutable_projection.rs).
