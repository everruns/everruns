---
type: Specification
title: Standalone session lifecycle and feed history custody
description: "Record updates, irreversible session identifiers, and private history custody after public deletion."
tags:
  - execution
  - data-plane-v2
  - standalone
  - durability
---

# Standalone session lifecycle and feed history custody

An installed gateway owns its standalone session records. Authenticated install
callers can update the public record and trusted live configuration. The update
uses Engine's shared configuration reducer, retains a digest and a small immutable
acknowledgement for command retries, and supports a revision precondition. A retry
with a changed payload is refused. Public responses project an explicit set of
configuration fields; future private Engine settings cannot appear automatically.
The session's identity, billing group and creation labels remain fixed. Unsupported
fields are refused rather than silently discarded. See
[`session_record.rs`](../../../crates/agentd/src/session/record.rs) and
[`session_dto.rs`](../../../crates/agentd/src/session/dto.rs).

## Local ownership and shutdown

A standalone installation acquires one exclusive data-directory lease before
opening keys, listeners or its WAL. Its private regular lock file remains in
place across restarts; symlinks, multiple hardlinks and permissive modes are
refused. The lease belongs to the installation's runtime owner, so a second
start cannot race either a live instance or unfinished shutdown I/O.

The installation owns the runtime that runs its node, executor, accepted HTTP
connections and nested background workers. Stop requests runtime shutdown;
shutdown and ordinary Drop join its teardown and blocking disk writes before
returning. Cancellation during startup or async shutdown retains this ownership.
A Drop executed inside that same runtime requests stop and uses an external
reaper; its lease still prevents reopen until teardown finishes. Generic in-node
turn execution has a separate runtime: this standalone boundary stops its owned
Raft writer, while already sent external calls may finish. It does not claim to
join arbitrary application tasks. See
[`serve_runtime.rs`](../../../crates/agentd/src/install/serve/lifetime.rs).

## Deletion and retry

Deletion permanently reserves the session identifier in its directory slot,
then fences and cleans every registered authority copy. Slot handoff carries
deleted identifiers with placement metadata, so a delayed create, import, move,
activation or restore command cannot revive the identifier. Before removing an
authority, the node copies its committed history into verified immutable packs
through bounded pages and records each page's progress in Raft. A failed copy
retains its frozen source, and a retry resumes from the committed prefix. The
removed runtime state is reclaimed outside the state write lock and Raft runtime.

The gateway acknowledges completion only after every registered member has applied
the tombstone. A lagging or unreachable member keeps deletion retryable. Session
scoped credentials in group configuration are removed through bounded scans and
mutation pages; the namespace fence rejects delayed config pushes that try to
restore those credentials. Shared group or agent credentials remain available to
other sessions. The public session becomes unavailable while its identifier stays
reserved. External calls already sent may finish, and their stale authority writes
remain fenced. See [`session_lifecycle.rs`](../../../crates/agentd/src/session/lifecycle.rs),
[`state_lifecycle.rs`](../../../crates/agentd/src/state/lifecycle.rs), and
[`scoped_records.rs`](../../../crates/agentd/src/session/scoped_records.rs).

These mutations require the new protocol ratchet across the fleet before the
first destructive step. Earlier active versions refuse them with an upgrade
instruction. Ordinary snapshot/restart replay preserves deletion. An explicit
historical whole-fleet restore selects the historical world, including its
then-current deletion state; logical deletion is not a physical archive erase.

## Feed owns its references

New event pointers bind their original branch and immutable manifest before
transport admission. Their deferred readers use the original source incarnation
and feed position, independently of current session placement. Destructive source
operations wait for the original raw feed prefix to drain; restore first freezes
and fences its source. See [immutable feed event custody](event-custody.md).

A feed transport acknowledgement transfers custody of its records. It does not
prove a deferred listener or warehouse worker has dereferenced event pointers.
Deleted sessions therefore retain only a tenant-bound immutable history descriptor,
with no executable state, stored secrets or parsed event tail. A separate private
fleet-authenticated reader supplies bounded pages after public session access
ends. It verifies the exact tenant again, including for retained history. Session
or public install credentials cannot use that private reader.

Hosted custody has no transport-Ack-based expiry. Standalone stream expansion
retains access for its advertised archive window. The source keeps explicit pack
custody pins independently of the next archived snapshot; snapshot pack references
also include retained history. Physical collection requires an explicit custody
release or erase policy. A crash before a page's Raft commit can leave a pinned
orphan, favouring retained storage over a missing acknowledged history range.
See [`deleted_history.rs`](../../../crates/agentd/src/session/deleted_history.rs) and
[segment packs](segment-packs.md).

Previous-version live readers remain usable only through an explicit readable
version check, exact tenant check and applied-index barrier. Authentication,
transport failures and expired retained history do not select that fallback.
The private reader preserves public event envelopes for standalone streams while
control-plane clients consume the existing bounded row contract.

## Evidence

The native [install suite](../../../crates/agentd-testkit/tests/consolidated/install.rs) exercises
record updates and retry conflicts, deletion, public/private access, tenant checks,
scoped credential preservation, identifier reuse refusal, and full restart.
State tests cover interrupted history copy, snapshot recovery, old executor writes,
slot handoff and late config additions. Pack tests prove custody survives collection
before any new archived snapshot exists. A lagging-member transport test proves
partial application cannot produce a successful deletion acknowledgement.
